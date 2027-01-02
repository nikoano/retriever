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
marker=$etc/.binary-sha256
repo=https://github.com/nikoano/retriever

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

download() {
	set -- -qfsSL --proto '=https' "$1" -o "$2" --globoff --proto-redir '=https'
	if [ -n "$netrc" ]; then
		# Данные зеркала нужны только на этом хосте.
		set -- "$@" --netrc-file "$netrc" --max-redirs 0
	fi
	curl "$@"
}

release_tag() {
	case "$1" in
		''|*[!v0-9.]*) fail 'некорректный тег релиза' ;;
	esac
	printf '%s\n' "$1" | grep -Exq 'v[0-9]+[.][0-9]+[.][0-9]+' ||
		fail 'ожидается тег релиза vX.Y.Z'
}

fetch_binary() {
	case "$(uname -m)" in
		x86_64|amd64) arch=amd64 ;;
		aarch64|arm64) arch=arm64 ;;
		*) fail 'поддерживаются Linux amd64 и arm64' ;;
	esac
	asset=retriever-linux-$arch
	tag=
	release=$repo/releases/latest/download
	if [ -n "$mirror" ]; then
		release=${mirror%/}
		case "$release" in
			*[[:space:]]*|*'@'*|*'?'*|*'#'*|*\\*) fail 'нужен URL зеркала без пароля, параметров и фрагмента' ;;
		esac
		printf '%s\n' "$release" | grep -Eq '^https://([[:alnum:]._-]+|\[[[:xdigit:]:.]+\])(:[0-9]+)?/' ||
			fail 'нужен HTTPS URL каталога релиза на зеркале'
		tag=${release##*/}
		release_tag "$tag"
	elif command -v cosign >/dev/null; then
		# Файлы и identity должны относиться к одному и тому же тегу.
		url=$(curl -qfsSL --proto '=https' "$repo/releases/latest" -o /dev/null --write-out '%{url_effective}')
		tag=${url#"$repo/releases/tag/"}
		[ "$url" = "$repo/releases/tag/$tag" ] || fail 'неожиданный адрес последнего релиза'
		release_tag "$tag"
		release=$repo/releases/download/$tag
	fi
	download "$release/SHA256SUMS" "$tmp/SHA256SUMS"
	download "$release/$asset" "$tmp/new"
	checksum=$(awk -v file="$asset" '$2 == file { print $1 }' "$tmp/SHA256SUMS")
	[ "${#checksum}" = 64 ] || fail "не найдена контрольная сумма $asset"
	actual=$(sha256sum "$tmp/new")
	[ "${actual%% *}" = "$checksum" ] || fail "не совпадает SHA-256 для $asset"
	if command -v cosign >/dev/null; then
		download "$release/$asset.sigstore.json" "$tmp/$asset.sigstore.json"
		cosign verify-blob --bundle "$tmp/$asset.sigstore.json" \
			--certificate-identity "$repo/.github/workflows/build.yml@refs/tags/$tag" \
			--certificate-oidc-issuer https://token.actions.githubusercontent.com \
			"$tmp/new" || fail "не удалось проверить подпись $asset для $tag"
	else
		echo 'Предупреждение: Cosign не найден, проверена только SHA-256. Подпись издателя не проверена.' >&2
	fi
}

check_unit() {
	[ ! -L "$file" ] || fail "$file — символическая ссылка"
	if [ -e "$file" ]; then
		grep -qx '# Managed by Retriever' "$file" || fail "неизвестный файл $file"
	fi
}

# .instances сохраняется после удаления вместе с настройками. Сам по себе
# этот файл не доказывает, что текущий бинарник установлен Retriever.
check_binary() {
	[ -e "$bin" ] || return 0
	[ -f "$bin" ] || fail "$bin не обычный файл"
	if [ -f "$marker" ]; then
		actual=$(sha256sum "$bin")
		[ "${actual%% *}" = "$(cat "$marker")" ] || fail "$bin изменён вне установщика"
	elif [ -f "$list" ]; then
		# В старых установках маркера нет. Проверяем оставшуюся управляемую службу.
		(
			while IFS= read -r id; do
				instance_paths "$id"
				if [ -f "$file" ]; then
					check_unit
					grep -Fxq "ExecStart=$bin run --config $conf" "$file" || grep -Fxq "command=$bin" "$file" || continue
					exit 0
				fi
			done < "$list"
			fail "$bin уже существует, принадлежность Retriever не подтверждена"
		)
	else
		[ "$local_bin" = "$bin" ] || fail "$bin уже существует"
	fi
}

mark_binary() {
	actual=$(sha256sum "$bin")
	printf '%s\n' "${actual%% *}" > "$tmp/marker"
	mv -f "$tmp/marker" "$marker"
}

as_service() {
	custom=$1
	shift
	chown root:retriever "$tmp"
	chmod 710 "$tmp"
	if command -v runuser >/dev/null; then
		set -- runuser -u retriever -- /bin/sh "$@"
	else
		set -- su -s /bin/sh retriever "$@"
	fi
	if [ "$custom" = yes ]; then
		echo "Для проверки $unit используется окружение установщика. Нужны те же переменные, что у службы." >&2
		"$@"
	else
		env -i PATH="$PATH" "$@"
	fi
}

check_config() {
	# Новый бинарник проверяется до замены, из каталога и с правами службы.
	if [ "$init" = systemd ]; then
		custom=no
		if systemctl show -p Environment -p EnvironmentFiles -p PassEnvironment --value "$unit.service" 2>/dev/null | grep -q . ||
		   [ -d "$file.d" ] || [ -d /etc/systemd/system/retriever@.service.d ]; then
			custom=yes
		fi
	elif [ -f "/etc/conf.d/$unit" ] || [ -f /etc/conf.d/retriever ]; then
		custom=yes
	else
		custom=no
	fi
	# shellcheck disable=SC2016
	as_service "$custom" -c 'cd "$1" && exec "$2" check --config "$3"' retriever-check "$work" "$1" "$conf"
}

# До успешной проверки конфигурации сохраняем файлы, подготовленные администратором.
prepare_path() {
	if [ -e "$1" ]; then
		stat -c "%u:%g %a $1" "$1" >> "$tmp/permissions"
	else
		echo "$1" >> "$tmp/created"
	fi
}

cleanup() {
	# После замены до конца перезапуска откат нужен также при сбое записи маркера или сигнале.
	if [ -f "$tmp/prev" ] && [ ! -e "$tmp/new" ]; then
		trap '' HUP INT TERM
		echo 'Возвращаю предыдущий бинарник Retriever' >&2
		mv -f "$tmp/prev" "$bin" || fail "не удалось вернуть $bin, резервная копия в $tmp/prev"
		mark_binary
		for old in $running; do
			instance_paths "$old"
			control restart || echo "Проверь службу $unit" >&2
		done
	fi
	if [ -f "$tmp/preflight" ]; then
		if [ -f "$tmp/edited" ]; then
			if [ -f "$tmp/original" ]; then
				mv -f "$tmp/original" "$conf"
				if [ -f "$tmp/backup" ]; then
					mv -f "$tmp/backup" "$conf.retr.bak"
				else
					rm -f "$conf.retr.bak"
				fi
			else
				rm -f "$conf"
			fi
		fi
		if [ -f "$tmp/permissions" ]; then
			while read -r owner mode path; do
				chown "$owner" "$path"
				chmod "$mode" "$path"
			done < "$tmp/permissions"
		fi
		if [ -f "$tmp/created" ]; then
			for path in "$conf" "$work" "$etc" "$data"; do
				if grep -Fxq "$path" "$tmp/created"; then
					if [ "$path" = "$conf" ]; then rm -f "$conf"; else rmdir "$path" 2>/dev/null || true; fi
				fi
			done
		fi
		if [ -e "$tmp/new-user" ]; then
			if command -v userdel >/dev/null; then userdel retriever; else deluser retriever; fi
		fi
	fi
	rm -rf "$tmp"
}

interactive_setup() {
	# При установке через curl | sh стандартный ввод занят скриптом.
	if [ -f "$conf" ]; then
		cp -p "$conf" "$tmp/original"
		if [ -f "$conf.retr.bak" ] && [ ! -L "$conf.retr.bak" ]; then
			cp -p "$conf.retr.bak" "$tmp/backup"
		fi
	fi
	"$candidate" setup --for-install -c "$conf" </dev/tty >/dev/tty
	[ -f "$conf" ] || fail 'мастер не создал конфигурацию'
	if [ ! -f "$tmp/original" ] || ! cmp -s "$tmp/original" "$conf"; then
		: > "$tmp/edited"
	fi
}

install_service() {
	check_unit
	[ ! -L "$conf" ] || fail "$conf — символическая ссылка"
	[ ! -L "$work" ] || fail "$work — символическая ссылка"
	[ ! -e "$conf" ] || [ -f "$conf" ] || fail "$conf не обычный файл"
	[ ! -e "$work" ] || [ -d "$work" ] || fail "$work не каталог"
	if [ ! -f "$conf" ] && [ "$name" != config ] && [ "$interactive" = no ]; then
		fail "подготовь $conf с отдельным портом до установки экземпляра"
	fi
	if [ ! -f "$bin" ]; then
		if [ -n "$local_bin" ]; then
			cp "$local_bin" "$tmp/new"
		else
			fetch_binary
		fi
	fi
	: > "$tmp/preflight"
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
		: > "$tmp/new-user"
		prepare_path "$etc"
		prepare_path "$data"
		mkdir -p "$etc" "$data"
		chown root:retriever "$etc" "$data"
		chmod 750 "$etc" "$data"
	fi
	candidate=$bin
	if [ -f "$tmp/new" ]; then
		chmod 755 "$tmp/new"
		candidate=$tmp/new
	fi
	prepare_path "$work"
	if [ "$interactive" = yes ]; then
		interactive_setup
	fi
	if [ ! -f "$tmp/edited" ]; then prepare_path "$conf"; fi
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
	mkdir -p "$work"
	chown retriever:retriever "$work"
	chmod 700 "$work"
	check_config "$candidate"
	rm "$tmp/preflight"
	if [ "$candidate" != "$bin" ]; then mv "$candidate" "$bin"; fi
	mark_binary
	grep -qx "$name" "$list" 2>/dev/null || echo "$name" >> "$list"
	if [ ! -e "$link" ] && [ ! -L "$link" ]; then
		ln -s retriever "$link"
	elif [ "$(readlink "$link" || true)" != retriever ]; then
		echo "$link уже занят, используй $bin" >&2
	fi
	write_service
	control enable
	restart_service || fail "служба $unit не запустилась, см. журнал"
	echo "Retriever: $unit, $conf"
}

update_binary() {
	if [ -n "$local_bin" ]; then
		if [ ! -f "$local_bin" ] || [ ! -s "$local_bin" ] || [ -L "$local_bin" ]; then
			fail 'для --from нужен обычный непустой файл'
		fi
		cp -- "$local_bin" "$tmp/new"
	else
		fetch_binary
	fi
	chmod 755 "$tmp/new"
	# Проверяем и при остановленных экземплярах. Пользователь службы нужен до любой замены.
	# shellcheck disable=SC2016
	version=$(as_service no -c 'exec "$1" version' retriever-version "$tmp/new") ||
		fail 'новый бинарник не запускается'
	case "$version" in *[[:cntrl:]]*) fail 'некорректная версия Retriever' ;; esac
	printf '%s\n' "$version" | grep -Eq '^retriever [0-9]+[.][0-9]+[.][0-9]+([+-][A-Za-z0-9.+-]+)?$' ||
		fail 'файл не сообщает версию Retriever'
	if [ -n "$mirror" ]; then
		[ "$version" = "retriever ${tag#v}" ] || fail 'версия бинарника не соответствует тегу зеркала'
	fi
	if [ -n "$expected" ] || [ -z "$local_bin$mirror" ]; then
		# shellcheck disable=SC2016
		current=$(as_service no -c 'exec "$1" version' retriever-version "$bin") || fail 'не удалось проверить установленную версию'
		if [ -n "$expected" ]; then
			[ "$current" = "retriever $expected" ] || fail 'установленная версия изменилась, повторите проверку'
			[ "$version" = "retriever $target_version" ] || fail 'версия бинарника не соответствует выпуску'
		fi
		# В самостоятельном скрипте также исключаем повторную установку и понижение.
		printf '%s\n' "$current" "$version" | grep -Eqv '^retriever [0-9]+[.][0-9]+[.][0-9]+$' &&
			fail 'для автоматического обновления нужны стабильные версии'
		if ! awk -v old="${current#retriever }" -v new="${version#retriever }" 'BEGIN {
			split(old, a, "[.]"); split(new, b, "[.]")
			for (i = 1; i <= 3; i++) {
				if (a[i] + 0 != b[i] + 0) exit !(b[i] + 0 > a[i] + 0)
			}
			exit 1
		}'; then
			echo "Нет более новой версии. Установлен $current"
			return
		fi
	fi
	running=
	while IFS= read -r id; do
		instance_paths "$id"
		check_unit
		if active; then
			check_config "$tmp/new"
			running="$running $id"
		else
			# После обычного удаления в списке остаются и ещё не переустановленные службы.
			case "$init:$?" in
				systemd:3|openrc:3|openrc:16|openrc:32) ;;
				*) [ ! -f "$file" ] || fail "не удалось определить состояние службы $unit" ;;
			esac
		fi
	done < "$list"
	ln "$bin" "$tmp/prev"
	mv -f "$tmp/new" "$bin"
	mark_binary
	for id in $running; do
		instance_paths "$id"
		restart_service || fail "ошибка запуска $unit после обновления"
	done
	rm "$tmp/prev"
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
	rm -f "$bin" "$marker"
	if [ "$purge" = yes ]; then
		if id -u retriever >/dev/null 2>&1; then
			if command -v userdel >/dev/null; then userdel retriever; else deluser retriever; fi
		fi
		while IFS= read -r id; do
			instance_paths "$id"
			rm -f "$conf"
			if [ -f "$conf.retr.bak" ] && [ ! -L "$conf.retr.bak" ] &&
			   head -n 1 "$conf.retr.bak" | grep -Eq '^# Retriever rollback SHA-256 [0-9a-f]{64}$'; then
				rm -f "$conf.retr.bak"
			fi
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
	interactive=no
	purge=no
	local_bin=
	mirror=
	netrc=
	expected=
	target_version=
	while [ "$#" -gt 0 ]; do
		case "$1" in
			-i|--interactive)
				[ "$command" = install ] || fail '--interactive допустим только при установке'
				interactive=yes ;;
			--instance)
				case "$command" in update|uninstall) fail "$command затрагивает все экземпляры" ;; esac
				instance=${2:?не задано имя экземпляра}
				[ "$instance" != config ] || fail 'имя config зарезервировано'
				shift ;;
			--purge)
				[ "$command" = uninstall ] || fail '--purge допустим только при удалении'
				purge=yes ;;
			--expected)
				[ "$command" = update ] || fail 'неожиданный параметр'
				expected=${2:?}
				target_version=${3:?}
				shift 2 ;;
			--from)
				case "$command" in install|update) ;; *) fail '--from допустим только при установке или обновлении' ;; esac
				[ -z "$local_bin$mirror" ] || fail 'нужен один источник бинарника'
				local_bin=${2:?не указан путь к бинарнику}
				shift ;;
			--mirror)
				[ "$command" = update ] || fail '--mirror допустим только при обновлении'
				[ -z "$local_bin$mirror" ] || fail 'нужен один источник бинарника'
				mirror=${2:?не указан URL каталога релиза}
				shift ;;
			--netrc-file)
				[ -z "$netrc" ] || fail 'повторный --netrc-file'
				netrc=${2:?не указан путь к файлу netrc}
				shift ;;
			*) fail "неизвестный параметр $1" ;;
		esac
		shift
	done
	if [ -n "$netrc" ]; then
		[ -n "$mirror" ] || fail '--netrc-file требует --mirror'
		if [ "$netrc" = - ] || [ ! -f "$netrc" ] || [ ! -r "$netrc" ]; then
			fail 'нужен доступный файл netrc'
		fi
	fi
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
	for path in "$etc" "$list" "$data" "$bin" "$marker"; do
		[ ! -L "$path" ] || fail "$path — символическая ссылка"
	done
	if [ ! -f "$list" ]; then
		[ "$command" = install ] || fail 'Retriever не установлен'
	elif [ "$command" = update ] && [ ! -x "$bin" ]; then
		fail 'Retriever не установлен'
	fi
	if [ "$command" = update ]; then
		# Список экземпляров при обновлении сохраняет inode. Блокировка живёт до выхода
		# установщика, включая откат. Дочерние процессы не должны наследовать дескриптор.
		exec 9< "$list"
		if command -v flock >/dev/null; then
			flock -n 9 || fail 'обновление уже выполняется или блокировка недоступна'
		elif command -v busybox >/dev/null && busybox --list | grep -qx flock; then
			busybox flock -n 9 || fail 'обновление уже выполняется или блокировка недоступна'
		else
			fail 'для обновления требуется flock из util-linux или BusyBox'
		fi
	fi
	check_binary
	if [ "$command" = uninstall ]; then uninstall; return; fi
	(umask 022; mkdir -p /usr/local/bin)
	tmp=$(mktemp -d /usr/local/bin/.retriever.XXXXXX)
	trap 'cleanup 9<&-' EXIT
	trap 'exit 1' HUP INT TERM
	case "$command" in
		install) install_service ;;
		update) update_binary 9<&- ;;
	esac
}

main "$@"
