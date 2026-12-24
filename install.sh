#!/bin/sh
set -eu
set -f
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH
umask 077

bin=/usr/local/bin/retriever
link=/usr/local/bin/retr
etc=/etc/retriever
data=/var/lib/retriever
list=$etc/.instances
release=https://github.com/nikoano/retriever/releases/latest/download

fail() {
	echo "retriever: $*" >&2
	exit 1
}

instance_paths() {
	name=$1
	case "$name" in
		''|[!a-zA-Z0-9]*|*[!a-zA-Z0-9_-]*) fail 'недопустимое имя экземпляра' ;;
	esac
	conf=$etc/$name.yaml
	work=$data/$name
	unit=retriever
	if [ "$init" = systemd ]; then
		[ "$name" = config ] || unit="retriever@$name"
		file=/etc/systemd/system/$unit.service
	else
		[ "$name" = config ] || unit="retriever.$name"
		file=/etc/init.d/$unit
	fi
}

active() {
	if [ "$init" = systemd ]; then
		systemctl is-active --quiet "$unit.service"
	else
		rc-service "$unit" status >/dev/null 2>&1
	fi
}

restart_service() {
	control restart && sleep 1 && active
}

control() {
	if [ "$init" = systemd ]; then
		if [ "$1" = logs ]; then
			journalctl -u "$unit.service" --no-pager -n 100
		else
			systemctl "$1" "$unit.service"
		fi
	else
		case "$1" in
			enable) rc-update add "$unit" default ;;
			disable) rc-update del "$unit" default ;;
			logs) tail -n 100 "/var/log/$unit.log" ;;
			*) rc-service "$unit" "$1" ;;
		esac
	fi
}

write_service() {
	if [ "$init" = systemd ]; then
		cat > "$tmp/unit" <<EOF
# Managed by Retriever
[Unit]
Description=Retriever ($name)
Wants=network-online.target
After=network-online.target

[Service]
User=retriever
Group=retriever
WorkingDirectory=$work
ExecStart=$bin run --config $conf
Restart=on-failure
RestartSec=5s
UMask=0077
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ReadWritePaths=$work

[Install]
WantedBy=multi-user.target
EOF
		chmod 644 "$tmp/unit"
	else
		cat > "$tmp/unit" <<EOF
#!/sbin/openrc-run
# Managed by Retriever
supervisor=supervise-daemon
command=$bin
command_args="run --config $conf"
command_user=retriever:retriever
directory=$work
respawn_delay=5
capabilities="^cap_net_bind_service"
no_new_privs=yes
umask=0077
output_log=/var/log/$unit.log
error_log=/var/log/$unit.log

start_pre() {
	# supervise-daemon открывает лог уже после смены пользователя.
	checkpath -f -m 0600 -o retriever:retriever "\$output_log"
}

status() {
	# Во время паузы перед перезапуском жив только supervise-daemon.
	if service_started; then
		local pid
		pid=\$(service_get_value child_pid)
		if [ -n "\$pid" ] && [ ! -d "/proc/\$pid" ]; then
			eerror "Процесс Retriever завершился, проверьте \$error_log"
			return 32
		fi
	fi
	default_status
}

depend() {
	need net
}
EOF
		chmod 755 "$tmp/unit"
	fi
	mv -f "$tmp/unit" "$file"
	if [ "$init" = systemd ]; then
		systemctl daemon-reload
	fi
}

fetch_binary() {
	case "$(uname -m)" in
		x86_64|amd64) arch=amd64 ;;
		aarch64|arm64) arch=arm64 ;;
		*) fail 'поддерживаются Linux amd64 и arm64' ;;
	esac
	asset=retriever-linux-$arch
	curl -qfsSL --proto '=https' "$release/SHA256SUMS" -o "$tmp/SHA256SUMS"
	curl -qfsSL --proto '=https' "$release/$asset" -o "$tmp/new"
	checksum=$(awk -v file="$asset" '$2 == file { print $1 }' "$tmp/SHA256SUMS")
	[ "${#checksum}" = 64 ] || fail "не найдена контрольная сумма $asset"
	actual=$(sha256sum "$tmp/new")
	[ "${actual%% *}" = "$checksum" ] || fail "не совпадает SHA-256 для $asset"
}

check_unit() {
	[ ! -L "$file" ] || fail "$file — символическая ссылка"
	if [ -e "$file" ]; then
		grep -qx '# Managed by Retriever' "$file" || fail "неизвестный файл $file"
	fi
}

install_service() {
	check_unit
	[ ! -L "$conf" ] || fail "$conf — символическая ссылка"
	if [ ! -f "$conf" ] && [ "$name" != config ]; then
		fail "подготовь $conf с отдельным портом до установки экземпляра"
	fi
	if [ ! -f "$bin" ]; then
		if [ -n "$local_bin" ]; then
			cp "$local_bin" "$tmp/new"
		else
			fetch_binary
		fi
	fi
	if [ ! -f "$list" ]; then
		if id -u retriever >/dev/null 2>&1; then
			fail 'пользователь retriever уже существует'
		fi
		if command -v useradd >/dev/null; then
			useradd -r -M -U -d "$data" -s /sbin/nologin retriever
		else
			addgroup -S retriever
			adduser -S -D -H -h "$data" -s /sbin/nologin -G retriever retriever
		fi
		mkdir -p "$etc" "$data"
		chown root:retriever "$etc" "$data"
		chmod 750 "$etc" "$data"
		: > "$list"
	fi
	if [ ! -f "$conf" ]; then
		cat > "$conf" <<'EOF'
socks:
  listen: "127.0.0.1:1080"
upstreams:
  - type: direct
EOF
	fi
	chown root:retriever "$conf"
	chmod 640 "$conf"
	[ ! -L "$work" ] || fail "$work — символическая ссылка"
	mkdir -p "$work"
	chown retriever:retriever "$work"
	chmod 700 "$work"
	if [ -f "$tmp/new" ]; then
		chmod 755 "$tmp/new"
		mv "$tmp/new" "$bin"
	fi
	if [ ! -e "$link" ] && [ ! -L "$link" ]; then
		ln -s retriever "$link"
	elif [ "$(readlink "$link" || true)" != retriever ]; then
		echo "$link уже занят, используй $bin" >&2
	fi
	(cd "$work" && "$bin" check --config "$conf")
	grep -qx "$name" "$list" || echo "$name" >> "$list"
	write_service
	control enable
	restart_service || fail "служба $unit не запустилась, см. журнал"
	echo "Retriever: $unit, $conf"
}

update_binary() {
	fetch_binary
	chmod 755 "$tmp/new"
	running=
	while IFS= read -r id; do
		instance_paths "$id"
		check_unit
		if active; then
			(cd "$work" && "$tmp/new" check --config "$conf")
			running="$running $id"
		fi
	done < "$list"
	ln "$bin" "$tmp/prev"
	mv -f "$tmp/new" "$bin"
	for id in $running; do
		instance_paths "$id"
		if ! restart_service; then
			echo "Ошибка запуска $unit, возвращаю предыдущий бинарник" >&2
			mv -f "$tmp/prev" "$bin"
			for old in $running; do
				instance_paths "$old"
				control restart || echo "Проверь службу $unit" >&2
			done
			exit 1
		fi
	done
}

uninstall() {
	while IFS= read -r id; do
		instance_paths "$id"
		check_unit
		if [ -f "$file" ]; then
			if [ "$init" = systemd ]; then
				systemctl disable --now "$unit.service"
			else
				control stop
				if [ -L "/etc/runlevels/default/$unit" ]; then control disable; fi
			fi
			rm -f "$file"
		fi
	done < "$list"
	if [ "$init" = systemd ]; then systemctl daemon-reload; fi
	if [ "$(readlink "$link" || true)" = retriever ]; then rm -f "$link"; fi
	rm -f "$bin"
	if [ "$purge" = yes ]; then
		if id -u retriever >/dev/null 2>&1; then
			if command -v userdel >/dev/null; then userdel retriever; else deluser retriever; fi
		fi
		while IFS= read -r id; do
			instance_paths "$id"
			rm -f "$conf"
			if [ "$init" = openrc ]; then rm -f "/var/log/$unit.log"; fi
			rm -rf "$work"
		done < "$list"
		rm -f "$list"
		rmdir "$etc" "$data" 2>/dev/null || true
	fi
}

main() {
	command=${1:-install}
	if [ "$#" -gt 0 ]; then shift; fi
	instance=config
	purge=no
	local_bin=
	while [ "$#" -gt 0 ]; do
		case "$1" in
			--instance)
				case "$command" in update|uninstall) fail "$command затрагивает все экземпляры" ;; esac
				instance=${2:?не задано имя экземпляра}
				[ "$instance" != config ] || fail 'имя config зарезервировано'
				shift ;;
			--purge)
				[ "$command" = uninstall ] || fail '--purge допустим только при удалении'
				purge=yes ;;
			--from)
				[ "$command" = install ] || fail '--from допустим только при установке'
				local_bin=${2:?не указан путь к бинарнику}
				shift ;;
			*) fail "неизвестный параметр $1" ;;
		esac
		shift
	done
	if [ -d /run/systemd/system ]; then
		init=systemd
	elif command -v rc-service >/dev/null; then
		init=openrc
	else
		fail 'требуется systemd или OpenRC'
	fi
	instance_paths "$instance"
	case "$command" in
		start|stop|restart|status|enable|disable|logs) control "$command"; return ;;
		install|update|uninstall) ;;
		*) fail "неизвестная команда $command" ;;
	esac
	[ "$(id -u)" = 0 ] || fail 'требуются права root'
	for path in "$etc" "$list" "$data" "$bin"; do
		[ ! -L "$path" ] || fail "$path — символическая ссылка"
	done
	if [ ! -f "$list" ]; then
		[ "$command" = install ] || fail 'Retriever не установлен'
		[ ! -e "$bin" ] || [ "$local_bin" = "$bin" ] || fail "$bin уже существует"
	elif [ "$command" = update ] && [ ! -x "$bin" ]; then
		fail 'Retriever не установлен'
	fi
	if [ "$command" = uninstall ]; then uninstall; return; fi
	(umask 022; mkdir -p /usr/local/bin)
	tmp=$(mktemp -d /usr/local/bin/.retriever.XXXXXX)
	trap 'rm -rf "$tmp"' EXIT
	trap 'exit 1' HUP INT TERM
	case "$command" in
		install) install_service ;;
		update) update_binary ;;
	esac
}

main "$@"
