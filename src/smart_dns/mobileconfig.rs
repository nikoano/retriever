use super::*;
use url::Url;

impl Config {
	pub fn mobileconfig(&self, dot: bool) -> Result<String> {
		let domain = rules::normalize(&self.domain).context("smartDns.domain required")?;
		let (protocol, key, value) = if dot {
			let addr = self.dot_addr().context("SmartDNS DoT is disabled")?;
			ensure!(addr.port() == 853, "Apple DoT requires port 853");
			("TLS", "ServerName", domain.clone())
		} else {
			let addr = self.doh_addr().context("SmartDNS DoH is disabled")?;
			let mut url = Url::parse(&format!("https://{domain}/dns-query"))?;
			url.set_port(Some(addr.port()))
				.map_err(|_| anyhow::anyhow!("invalid DoH port"))?;
			("HTTPS", "ServerURL", url.to_string())
		};
		let profile = uuid::Uuid::new_v4();
		let identifier = format!("io.github.nikoano.retriever.{profile}");
		let dns = uuid::Uuid::new_v4();
		Ok(format!(
			r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>PayloadType</key><string>Configuration</string>
	<key>PayloadVersion</key><integer>1</integer>
	<key>PayloadIdentifier</key><string>{identifier}</string>
	<key>PayloadUUID</key><string>{profile}</string>
	<key>PayloadDisplayName</key><string>Retriever SmartDNS · {domain} ({protocol})</string>
	<key>PayloadContent</key>
	<array>
		<dict>
			<key>PayloadType</key><string>com.apple.dnsSettings.managed</string>
			<key>PayloadVersion</key><integer>1</integer>
			<key>PayloadIdentifier</key><string>{identifier}.dns</string>
			<key>PayloadUUID</key><string>{dns}</string>
			<key>PayloadDisplayName</key><string>Retriever SmartDNS</string>
			<key>DNSSettings</key>
			<dict>
				<key>DNSProtocol</key><string>{protocol}</string>
				<key>{key}</key><string>{value}</string>
			</dict>
		</dict>
	</array>
</dict>
</plist>
"#
		))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_enabled_dns_endpoints_are_exported() -> Result<()> {
		let cfg: Config =
			noyalib::from_str("domain: DNS.Example.org\ntls: {mode: auto, directory: ./secret}")?;
		let doh = cfg.mobileconfig(false)?;
		assert!(doh.contains("https://dns.example.org/dns-query"));
		assert!(!doh.contains("secret") && !doh.contains("ServerName"));
		let dot = cfg.mobileconfig(true)?;
		assert!(dot.contains("<key>ServerName</key><string>dns.example.org</string>"));
		assert!(!dot.contains("ServerURL"));
		for xml in [&doh, &dot] {
			let prefix = "<key>PayloadIdentifier</key><string>io.github.nikoano.retriever.";
			assert_eq!(xml.matches(prefix).count(), 2);
		}
		let cfg: Config = noyalib::from_str(
			"domain: dns.example.org\ndoh: {listen: '0.0.0.0:8443'}\ndot: {listen: '0.0.0.0:8853'}",
		)?;
		assert!(cfg.mobileconfig(true).is_err());
		assert!(
			cfg.mobileconfig(false)?
				.contains("https://dns.example.org:8443/dns-query")
		);
		let cfg: Config = noyalib::from_str(
			"domain: dns.example.org\ndoh: {enabled: false}\ndot: {enabled: false}",
		)?;
		assert!(cfg.mobileconfig(true).is_err() && cfg.mobileconfig(false).is_err());
		Ok(())
	}
}
