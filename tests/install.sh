#!/bin/sh
# Запуск из корня проекта от root с busybox-static. Службы, загрузки и аккаунты имитируются в chroot.
set -eu
[ "$(id -u)" -eq 0 ] || exit 77
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/bin" "$root/etc" "$root/var" "$root/run" "$root/dev"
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
		case "$4" in
			*/SHA256SUMS)
				check=$(sha256sum /artifact)
				echo "${check%% *}  retriever-linux-amd64" > "$6"
				echo "${check%% *}  retriever-linux-arm64" >> "$6" ;;
			*/retriever-linux-*)
				cp /artifact "$6"
				if [ -f /corrupt ]; then echo bad >> "$6"; fi ;;
			*) exit 12 ;;
		esac ;;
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
[ "$1" = check ] && [ "$2" = --config ] && [ -f "$3" ] && ! grep -q '^invalid' "$3"
exit $?
EOF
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
	touch /corrupt
	if sh /install.sh install; then exit 1; fi
	[ ! -e /usr/local/bin/retriever ]
	[ ! -e "$unit" ]
	rm /corrupt
	sh /install.sh install
	grep -q 127.0.0.1:1080 /etc/retriever/config.yaml
	grep -q '/usr/local/bin/retriever' "$unit"
	test -x /usr/local/bin/retr
	test -e "/run/$main"
	if sh /install.sh install --instance ../bad; then exit 1; fi
	if sh /install.sh install --instance test; then exit 1; fi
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
	cp /artifact /old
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
	sh /install.sh uninstall
	test ! -e /usr/local/bin/retriever
	test ! -L /usr/local/bin/retr
	test ! -e "$unit"
	test -e /var/lib/retriever/config/existing
	grep -qx custom /etc/retriever/test.yaml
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
