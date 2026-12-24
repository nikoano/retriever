FROM gradle:9.6.1-jdk21 AS gradle
FROM rust:1.100.1-slim-bookworm AS build
COPY --from=gradle /opt/java/openjdk /opt/java/openjdk
COPY --from=gradle /opt/gradle /opt/gradle
ENV JAVA_HOME=/opt/java/openjdk ANDROID_HOME=/opt/android-sdk CARGO_BUILD_JOBS=3
ENV ANDROID_NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358 \
	PATH=$JAVA_HOME/bin:/opt/gradle/bin:$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/build-tools/36.0.0:$PATH
RUN apt-get update && apt-get install -y --no-install-recommends \
	curl unzip python3 openssl cmake make libfontconfig1 \
	&& rm -rf /var/lib/apt/lists/* \
	&& rustup target add aarch64-linux-android x86_64-linux-android
RUN curl -fsSL --retry 3 https://dl.google.com/android/repository/commandlinetools-linux-13114758_latest.zip -o /tmp/tools.zip \
	&& echo '7ec965280a073311c339e571cd5de778b9975026cfcbe79f2b1cdcb1e15317ee  /tmp/tools.zip' | sha256sum -c - \
	&& mkdir -p "$ANDROID_HOME/cmdline-tools" \
	&& unzip -q /tmp/tools.zip -d /tmp/tools \
	&& mv /tmp/tools/cmdline-tools "$ANDROID_HOME/cmdline-tools/latest" \
	&& rm -rf /tmp/tools /tmp/tools.zip \
	&& yes | sdkmanager --licenses >/dev/null \
	&& sdkmanager "platform-tools" "platforms;android-35" "build-tools;36.0.0" "ndk;28.2.13676358"

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY vendor/ vendor/
COPY sites/ sites/
COPY examples/ examples/
COPY desktop/ desktop/
COPY ios/ ios/
COPY android/ android/
RUN --mount=type=cache,target=/root/.gradle/caches \
	--mount=type=cache,target=/usr/local/cargo/registry \
	--mount=type=cache,target=/usr/local/cargo/git \
	--mount=type=cache,id=retriever-android,target=/src/target,sharing=locked \
	touch src/lib.rs android/native/src/lib.rs \
	&& gradle --no-daemon --max-workers=3 -Pkotlin.compiler.execution.strategy=in-process -p android assembleRelease

RUN --mount=type=bind,source=packaging,target=/packaging,ro \
	--mount=type=tmpfs,target=/tmp \
	version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["package"]["version"])') \
	&& mkdir -p "/out/$version" \
	&& bash /packaging/sign-android.sh "/out/$version/retriever-android.apk" /packaging/android.env

FROM scratch
COPY --from=build /out/ /
