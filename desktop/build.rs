fn main() {
	println!("cargo:rerun-if-changed=assets/retriever.ico");
	println!("cargo:rerun-if-changed=assets/retriever.rc");
	if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
		let version = [
			concat!("RETRIEVER_MAJOR=", env!("CARGO_PKG_VERSION_MAJOR")),
			concat!("RETRIEVER_MINOR=", env!("CARGO_PKG_VERSION_MINOR")),
			concat!("RETRIEVER_PATCH=", env!("CARGO_PKG_VERSION_PATCH")),
			concat!("RETRIEVER_VERSION=", env!("CARGO_PKG_VERSION")),
		];
		embed_resource::compile("assets/retriever.rc", version)
			.manifest_required()
			.unwrap();
	}
}
