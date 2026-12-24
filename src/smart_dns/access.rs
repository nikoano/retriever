use ipnet::IpNet;
use serde::Deserialize;
use std::net::IpAddr;

#[derive(Clone, Default, Deserialize, Hash)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Access {
	allow: Option<Vec<Prefix>>,
	deny: Vec<Prefix>,
}

#[derive(Clone, Deserialize, Hash)]
#[serde(try_from = "String")]
struct Prefix(IpNet);

impl TryFrom<String> for Prefix {
	type Error = &'static str;

	fn try_from(s: String) -> Result<Self, Self::Error> {
		if let Ok(ip) = s.parse::<IpAddr>() {
			return Ok(Self(ip.to_canonical().into()));
		}
		let mut net = s
			.parse::<IpNet>()
			.map_err(|_| "expected IP address or CIDR")?;
		// В dual-stack сокете IPv4-клиент виден как ::ffff:a.b.c.d.
		let addr = net.addr().to_canonical();
		if addr != net.addr() {
			let bits = net
				.prefix_len()
				.checked_sub(96)
				.ok_or("invalid mapped IPv4 prefix")?;
			net = IpNet::new(addr, bits).map_err(|_| "invalid mapped IPv4 prefix")?;
		}
		Ok(Self(net.trunc()))
	}
}

impl Access {
	pub(super) fn permits(&self, ip: IpAddr) -> bool {
		let addr = ip.to_canonical();
		let matches = |p: &Prefix| p.0.contains(&addr);
		!self.deny.iter().any(matches)
			&& self
				.allow
				.as_ref()
				.is_none_or(|nets| nets.iter().any(matches))
	}

	pub(super) fn restricted(&self) -> bool {
		self.allow.as_ref().is_some_and(|nets| {
			let list: Vec<_> = nets.iter().map(|p| p.0).collect();
			IpNet::aggregate(&list).iter().all(|n| n.prefix_len() != 0)
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use anyhow::Result;

	#[test]
	fn addresses_ranges_and_deny_precedence() -> Result<()> {
		let acl: Access = noyalib::from_str(
			"allow: [192.0.2.0/24, '2001:db8::1', 10.1.1.1]\ndeny: [192.0.2.33, '::ffff:192.0.2.128/121']",
		)?;
		for permit in ["192.0.2.1", "::ffff:192.0.2.32", "2001:db8::1", "10.1.1.1"] {
			assert!(acl.permits(permit.parse()?), "{permit}");
		}
		for reject in [
			"192.0.2.33",
			"::ffff:192.0.2.33",
			"192.0.2.254",
			"192.0.3.1",
			"2001:db8::2",
		] {
			assert!(!acl.permits(reject.parse()?), "{reject}");
		}
		assert!(acl.restricted());
		let empty: Access = noyalib::from_str("allow: []")?;
		assert!(!empty.permits("127.0.0.1".parse()?));
		for open in [
			"{}",
			"deny: [10.0.0.0/8]",
			"allow: ['::/0']",
			"allow: [0.0.0.0/1,128.0.0.0/1]",
		] {
			assert!(!noyalib::from_str::<Access>(open)?.restricted(), "{open}");
		}
		Ok(())
	}
}
