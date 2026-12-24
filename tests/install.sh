#!/bin/sh
# Запуск из корня проекта от root с busybox-static. Службы, загрузки и аккаунты имитируются в chroot.
set -eu
[ "$(id -u)" -eq 0 ] || exit 77
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
umask 022
chmod 755 "$root"
mkdir -p "$root/var/lib" "$root/usr/local/bin" "$root/bin" "$root/etc" "$root/var" "$root/run" "$root/dev"
touch "$root/dev/null"
cp "$(command -v busybox)" "$root/bin/busybox"
cp install.sh "$root/"
printf 'root:x:0:0::/:/bin/sh\n' > "$root/etc/passwd"
printf 'root:x:0:\n' > "$root/etc/group"
chroot "$root" /bin/busybox --install -s /bin

cat > "$root/bin/fake" <<'STUB'
#!/bin/sh
set -eu
tool=${0##*/}
echo "$tool $*" >> /log
case "$tool" in
	sleep) ;;
	curl)
		if [ "$4" = https://github.com/nikoano/retriever/releases/latest ]; then
			[ "$5 $6 $7 $8" = '-o /dev/null --write-out %{url_effective}' ]
			cat /release-url
			exit 0
		fi
		case "$4" in
			*/retriever-linux-*.sigstore.json)
				[ ! -f /no-bundle ] || exit 22
				echo "${4##*/}" > "$6" ;;
			*/SHA256SUMS)
				check=$(sha256sum /artifact)
				echo "${check%% *}  retriever-linux-amd64" > "$6"
				echo "${check%% *}  retriever-linux-arm64" >> "$6" ;;
			*/retriever-linux-*)
				cp /artifact "$6"
				if [ -f /corrupt ]; then echo bad >> "$6"; fi ;;
			*) exit 12 ;;
		esac ;;
	cosign)
		[ "$#" = 8 ] && [ "$1 $2" = 'verify-blob --bundle' ] || exit 1
		[ "$4" = --certificate-identity ]
		[ "$5" = https://github.com/nikoano/retriever/.github/workflows/build.yml@refs/tags/v1.2.3 ]
		[ "$6 $7" = '--certificate-oidc-issuer https://token.actions.githubusercontent.com' ]
		case "$(uname -m)" in
			x86_64|amd64) arch=amd64 ;;
			aarch64|arm64) arch=arm64 ;;
			*) exit 1 ;;
		esac
		[ "$(cat "$3")" = "retriever-linux-$arch.sigstore.json" ]
		cmp /artifact "$8"
		[ ! -f /bad-signature ] ;;
	useradd|adduser)
		echo 'retriever:x:381:381::/:/bin/false' >> /etc/passwd
		echo 'retriever:x:381:' >> /etc/group ;;
	userdel|deluser)
		sed -i '/^retriever:/d' /etc/passwd /etc/group ;;
	systemctl)
		case "$1" in
			restart|start) ! grep -q '^bad-start' /usr/local/bin/retriever && touch "/run/$2" ;;
			stop) rm -f "/run/$2" ;;
			is-active) [ -e "/run/$3" ] ;;
			disable) if [ "$2" = --now ]; then rm -f "/run/$3"; fi ;;
		esac ;;
	rc-service)
		case "$2" in
			restart|start) ! grep -q '^bad-start' /usr/local/bin/retriever && touch "/run/$1" ;;
			stop) rm -f "/run/$1" ;;
			status) [ -e "/run/$1" ] ;;
		esac ;;
	rc-update)
		case "$1" in
			add) ln -sf "/etc/init.d/$2" "/etc/runlevels/default/$2" ;;
			del) rm "/etc/runlevels/default/$2" ;;
		esac ;;
esac
STUB
chmod 755 "$root/bin/fake"

chroot "$root" /bin/sh -eu <<'TEST'
cd /bin
for app in sleep curl systemctl useradd userdel addgroup adduser deluser rc-service rc-update; do
	ln -sf fake "$app"
done
cd /
cat > /artifact <<'EOF'
#!/bin/sh
set -eu
[ "$(id -u)" = 381 ]
[ "$(pwd)" = "/var/lib/retriever/$(basename "$3" .yaml)" ]
[ -r "$3" ]
if [ -f /expect-env ]; then
	test "${RETR_MIRROR__AUTH__PASSWORD:-}" = custom
else
	test -z "${RETR_MIRROR__AUTH__PASSWORD:-}"
fi
[ "$1" = check ] && [ "$2" = --config ] && [ -f "$3" ] && ! grep -q '^invalid' "$3"
exit $?
EOF
export RETR_MIRROR__AUTH__PASSWORD=unexpected
for init in systemd openrc; do
	if [ "$init" = systemd ]; then
		mkdir -p /run/systemd/system /etc/systemd/system
		main=retriever.service
		named=retriever@test.service
		unit=/etc/systemd/system/$main
	else
		rm -rf /run/systemd
		rm /bin/useradd /bin/userdel
		mkdir -p /etc/init.d /etc/runlevels/default
		main=retriever
		named=retriever.test
		unit=/etc/init.d/$main
	fi
	# При наличии Cosign сбой проверки должен останавливать установку и обновление.
	: > /log
	ln -s fake /bin/cosign
	for address in https://github.com/nikoano/retriever/releases/tag/master https://example.org/releases/tag/v1.2.3; do
		echo "$address" > /release-url
		if sh /install.sh install; then exit 1; fi
		test ! -e /usr/local/bin/retriever
	done
	echo https://github.com/nikoano/retriever/releases/tag/v1.2.3 > /release-url
	for error in no-bundle bad-signature; do
		touch "/$error"
		if sh /install.sh install; then exit 1; fi
		test ! -e /usr/local/bin/retriever
		rm "/$error"
	done
	sh /install.sh install
	for suffix in SHA256SUMS retriever-linux-; do
		grep -Fq "https://github.com/nikoano/retriever/releases/download/v1.2.3/$suffix" /log
	done
	if grep -q 'releases/latest/download/' /log; then exit 1; fi
	cp /artifact /signed
	echo '# new' >> /artifact
	touch /bad-signature
	if sh /install.sh update; then exit 1; fi
	cmp /signed /usr/local/bin/retriever
	rm /bad-signature
	sh /install.sh update
	cmp /artifact /usr/local/bin/retriever
	touch /bad-signature
	sh /install.sh uninstall --purge
	sh /install.sh install --from /artifact
	sh /install.sh uninstall --purge
	rm /bad-signature /bin/cosign
	: > /log

	touch /corrupt
	if sh /install.sh install; then exit 1; fi
	[ ! -e /usr/local/bin/retriever ]
	[ ! -e "$unit" ]
	rm /corrupt
	mkdir -p /etc/retriever
	echo invalid > /etc/retriever/config.yaml
	chmod 600 /etc/retriever/config.yaml
	if sh /install.sh install; then exit 1; fi
	test ! -e /usr/local/bin/retriever
	test ! -e /usr/local/bin/retr
	test ! -e /var/lib/retriever/config
	test ! -e /etc/retriever/.instances
	test ! -e "$unit"
	test "$(stat -c '%u:%g %a' /etc/retriever/config.yaml)" = '0:0 600'
	grep -qx invalid /etc/retriever/config.yaml
	if id -u retriever >/dev/null 2>&1; then exit 1; fi
	rm /etc/retriever/config.yaml
	sh /install.sh install 2>/warning
	grep -q 'Cosign.*SHA-256' /warning
	grep -q 127.0.0.1:1080 /etc/retriever/config.yaml
	grep -q '/usr/local/bin/retriever' "$unit"
	test -x /usr/local/bin/retr
	test -e "/run/$main"
	if sh /install.sh install --instance ../bad; then exit 1; fi
	if sh /install.sh install --instance test; then exit 1; fi
	echo invalid > /etc/retriever/test.yaml
	if sh /install.sh install --instance test; then exit 1; fi
	test ! -e /var/lib/retriever/test
	grep -qx invalid /etc/retriever/test.yaml
	test "$(cat /etc/retriever/.instances)" = config
	echo custom > /etc/retriever/test.yaml
	sh /install.sh install --instance test
	test -e "/run/$named"
	if [ "$init" = openrc ]; then
		(
			. /etc/init.d/retriever.test
			checkpath() { test "$*" = "-f -m 0600 -o retriever:retriever /var/log/retriever.test.log"; }
			start_pre
			service_started() { return 0; }
			service_get_value() { test "$1" = child_pid && echo 123; }
			default_status() { return 0; }
			eerror() { :; }
			if status; then exit 1; else test "$?" = 32; fi
		)
	fi
	sh /install.sh stop --instance test
	test ! -e "/run/$named"
	# Предыдущие версии устанавливали службу без контрольной суммы бинарника.
	rm /etc/retriever/.binary-sha256
	cp /artifact /old
	chmod 600 /etc/retriever/config.yaml
	if sh /install.sh update; then exit 1; fi
	chmod 640 /etc/retriever/config.yaml
	echo '# update' >> /artifact
	echo invalid >> /etc/retriever/config.yaml
	if sh /install.sh update; then exit 1; fi
	cmp /old /usr/local/bin/retriever
	sed -i '/^invalid/d' /etc/retriever/config.yaml
	echo 'bad-start' >> /artifact
	if sh /install.sh update; then exit 1; fi
	cmp /old /usr/local/bin/retriever
	sed -i '/^bad-start/d' /artifact
	sh /install.sh update
	cmp /artifact /usr/local/bin/retriever
	test ! -e "/run/$named"
	test -e "/run/$main"
	grep -qx custom /etc/retriever/test.yaml
	touch /var/lib/retriever/config/existing
	if [ "$init" = systemd ]; then
		mkdir "$unit.d"
	else
		mkdir -p /etc/conf.d
		touch /etc/conf.d/retriever
	fi
	touch /expect-env
	RETR_MIRROR__AUTH__PASSWORD=custom sh /install.sh update
	if [ "$init" = systemd ]; then rmdir "$unit.d"; else rm /etc/conf.d/retriever; fi
	rm /expect-env

	# Даже при наличии службы установщик не должен заменять или удалять чужой файл.
	cp /usr/local/bin/retriever /saved
	echo foreign > /usr/local/bin/retriever
	for command in install update uninstall; do
		if sh /install.sh "$command"; then exit 1; fi
		grep -qx foreign /usr/local/bin/retriever
		test -f "$unit"
	done
	cp /saved /usr/local/bin/retriever
	sh /install.sh uninstall
	test ! -e /usr/local/bin/retriever
	test ! -L /usr/local/bin/retr
	test ! -e "$unit"
	test -e /var/lib/retriever/config/existing
	grep -qx custom /etc/retriever/test.yaml
	echo foreign > /usr/local/bin/retriever
	for command in install update uninstall; do
		if sh /install.sh "$command"; then exit 1; fi
		grep -qx foreign /usr/local/bin/retriever
	done
	rm /usr/local/bin/retriever
	touch /usr/local/bin/retr
	sh /install.sh install --from /artifact
	sh /install.sh uninstall --purge
	test -f /usr/local/bin/retr
	rm /usr/local/bin/retr
	test ! -e /etc/retriever
	test ! -e /var/lib/retriever
	echo "$init OK"
done
TEST
