use super::*;
use crate::config::Upstream as Exit;
use anyhow::Result;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn per_listener_and_upstream_bytes_have_separate_directions() -> Result<()> {
	let net = Network::new(vec![Exit::Direct], true, false, false, &Default::default())?;
	let base = &net.metrics;
	let first = base.register(
		"west",
		"socks5",
		"127.0.0.1:1081".parse()?,
		vec!["one".into()],
	);
	let second = base.register(
		"east",
		"http",
		"127.0.0.1:1082".parse()?,
		vec!["two".into()],
	);
	let (inbound, outbound) = tokio::io::duplex(128);
	let mut from = first.measure(inbound, Service::Socks);
	let (_, stats, _) = net.upstream_stats().next().unwrap();
	stats.record(true);
	let mut to = stats.measure(Box::new(outbound));
	to.write_all(b"request").await?;
	let mut buffer = [0; 7];
	from.read_exact(&mut buffer).await?;
	from.write_all(b"answer").await?;
	to.read_exact(&mut buffer[..6]).await?;
	let data = snapshot(&net, None);
	let input = &data.listeners[0];
	let output = &data.upstreams[0];
	assert_eq!(data.listeners.len(), 2);
	assert_eq!(input.name, "west");
	assert_eq!(input.kind, "socks5");
	assert_eq!(input.listen, "127.0.0.1:1081");
	assert_eq!(input.via, ["one"]);
	assert_eq!(
		(input.traffic.rx, input.traffic.tx, input.traffic.active),
		(7, 6, 1)
	);
	assert_eq!(
		(output.traffic.rx, output.traffic.tx, output.traffic.active),
		(6, 7, 1)
	);
	assert_eq!(output.status, "ok");
	assert_eq!(data.listeners[1].traffic.total, 0);
	assert_eq!(
		(data.totals.rx, data.totals.tx, data.totals.active),
		(7, 6, 1)
	);
	drop((from, to));
	let early = second.connection(Service::Http);
	assert_eq!(snapshot(&net, None).totals.active, 1);
	second.fail(Service::Http);
	drop(early);
	stats.record(false);
	let next = snapshot(&net, None);
	assert_eq!(next.totals.active, 0);
	assert_eq!(next.listeners[0].traffic.active, 0);
	assert_eq!(next.listeners[1].traffic.total, 1);
	assert_eq!(next.listeners[1].traffic.errors, 1);
	assert_eq!((next.totals.total, next.totals.errors), (2, 1));
	assert_eq!(next.upstreams[0].traffic.active, 0);
	assert_eq!(next.upstreams[0].traffic.total, 2);
	assert_eq!(next.upstreams[0].traffic.errors, 1);
	assert_eq!(next.upstreams[0].status, "error");
	Ok(())
}

#[test]
fn listener_reuse_and_rollback_preserve_counters() -> Result<()> {
	let base = Metrics::new(true);
	let addr = "127.0.0.1:1080".parse()?;
	let register = |name: &str, via: &str| base.register(name, "socks5", addr, vec![via.into()]);
	let old = register("desk", "a");
	let session = old.measure((), Service::Socks);
	let backup = base.checkpoint();
	let same = register("desk", "a");
	assert_eq!(same.checkpoint().len(), 1);
	assert_eq!(same.checkpoint()[0].view().traffic.active, 1);
	let changed = register("desk", "b");
	assert_eq!(changed.checkpoint()[0].view().traffic.active, 0);
	drop(changed.measure((), Service::Socks));
	register("extra", "direct");
	base.retain(&["extra".into()]);
	assert_eq!(base.checkpoint().len(), 1);
	assert_eq!(base.checkpoint()[0].name, "extra");
	base.restore(backup);
	assert_eq!(base.checkpoint()[0].view().traffic.active, 1);
	drop(session);
	assert_eq!(base.checkpoint()[0].view().traffic.active, 0);
	assert_eq!(base.totals().0, 2);
	Ok(())
}

#[test]
fn udp_and_dns_payloads_count_once_and_prometheus_quotes_labels() -> Result<()> {
	let net = Network::new(vec![Exit::Direct], true, false, false, &Default::default())?;
	let m = &net.metrics;
	let udp = m.register("socks", "socks5", "127.0.0.1:1080".parse()?, vec![]);
	let dns = m.register("resolver", "dns", "127.0.0.1:53".parse()?, vec![]);
	let (_, up, _) = net.upstream_stats().next().unwrap();
	let session = up.associate();
	up.udp_setup(true);
	udp.udp(true, 12);
	udp.udp(false, 34);
	up.datagram(true, 12);
	up.datagram(false, 34);
	dns.dns(true, false, 55, 66);
	dns.dns(false, true, 1, 1);
	let data = snapshot(&net, None);
	assert_eq!((data.totals.rx, data.totals.tx), (68, 101));
	assert_eq!((data.udp.rx, data.udp.tx), (12, 34));
	assert_eq!(data.dns.requests, 2);
	assert_eq!(data.dns.proxied, 1);
	assert_eq!(data.dns.errors, 1);
	assert_eq!(data.listeners[1].traffic.rx, 56);
	assert_eq!(data.listeners[1].traffic.tx, 67);
	assert_eq!(data.upstreams[0].traffic.rx, 34);
	assert_eq!(data.upstreams[0].traffic.tx, 12);
	assert_eq!(data.upstreams[0].traffic.active, 1);
	assert_eq!(data.upstreams[0].status, "ok");
	drop(session);
	assert_eq!(snapshot(&net, None).upstreams[0].traffic.active, 0);
	let _input = net
		.metrics
		.register("a\"\n\\b", "socks5", "127.0.0.1:2345".parse()?, vec![]);
	let report = Report::render(&net, None)?;
	assert!(report.contains(r#"listener="a\"\n\\b""#));
	assert!(report.contains("# TYPE retriever_listener_received_bytes_total counter\n"));
	assert!(report.contains("retriever_udp_bytes_total{direction=\"to_target\"} 12\n"));
	assert!(report.contains("retriever_udp_bytes_total{direction=\"to_client\"} 34\n"));
	assert!(report.contains(
		"retriever_listener_received_bytes_total{listener=\"socks\",type=\"socks5\"} 12\n"
	));
	assert!(
		report.contains(
			"retriever_upstream_sent_bytes_total{upstream=\"1\",transport=\"direct\"} 12\n"
		)
	);
	Ok(())
}
