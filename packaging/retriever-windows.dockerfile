FROM rust:1.100.1-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends \
	gcc-mingw-w64-x86-64-posix nasm cmake make wine64 python3 curl unzip wixl msitools \
	&& rm -rf /var/lib/apt/lists/* \
	&& rustup target add x86_64-pc-windows-gnu

ENV GPUI_SHADERS_DIR=/shaders PATH=/usr/lib/wine:$PATH CARGO_PROFILE_RELEASE_LTO=off
WORKDIR /shaders
RUN curl -fsSL --retry 3 https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.cpp/10.0.26100.8249/microsoft.windows.sdk.cpp.10.0.26100.8249.nupkg -o sdk.zip \
	&& echo 'f8787b2f6678164ae789bdca6247e696c2a0f529a39ceb969d6ef3d69a987131  sdk.zip' | sha256sum -c - \
	&& unzip -j sdk.zip 'c/bin/10.0.26100.0/x64/fxc.exe' 'c/bin/10.0.26100.0/x64/d3dcompiler_47.dll' && rm sdk.zip

WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
	--mount=type=cache,target=/usr/local/cargo/git \
	--mount=type=cache,id=retriever-windows,target=/src/target,sharing=locked \
	--mount=type=tmpfs,target=/tmp \
	sh packaging/compile-shaders.sh \
	&& touch src/lib.rs desktop/src/main.rs desktop/build.rs \
	&& cargo build --locked --release -j 2 -p retriever-desktop --target x86_64-pc-windows-gnu \
	&& version=$(python3 -c 'import tomllib; print(tomllib.load(open("desktop/Cargo.toml", "rb"))["package"]["version"])') \
	&& mkdir -p "/out/$version" \
	&& exe="/out/$version/retriever-desktop-windows-amd64-portable.exe" \
	&& x86_64-w64-mingw32-strip --strip-unneeded -o "$exe" target/x86_64-pc-windows-gnu/release/retriever-desktop.exe \
	&& python3 packaging/build-msi.py "$exe" /out

FROM scratch
COPY --from=build /out/ /
