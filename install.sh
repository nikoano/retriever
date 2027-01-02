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

message() {
	case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in
		[eE][nN]|[eE][nN][-_.@]*) printf '%s\n' "$2" ;;
		[zZ][hH]|[zZ][hH][-_.@]*) printf '%s\n' "$3" ;;
		*) printf '%s\n' "$1" ;;
	esac
}

fail() {
	message "retriever: $1" "retriever: $2" "retriever: $3" >&2
	exit 1
}

instance_paths() {
	name=$1
	case "$name" in
		''|[!a-zA-Z0-9]*|*[!a-zA-Z0-9_-]*) fail 'недопустимое имя экземпляра' 'invalid instance name' '实例名称无效' ;;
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
			case "\${LC_ALL:-\${LC_MESSAGES:-\${LANG:-}}}" in
				[eE][nN]|[eE][nN][-_.@]*) eerror "Retriever exited, check \$error_log" ;;
				[zZ][hH]|[zZ][hH][-_.@]*) eerror "Retriever 进程已退出，请检查 \$error_log" ;;
				*) eerror "Процесс Retriever завершился, проверьте \$error_log" ;;
			esac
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
		''|*[!v0-9.]*) fail 'некорректный тег релиза' 'invalid release tag' '发布标签无效' ;;
	esac
	printf '%s\n' "$1" | grep -Exq 'v[0-9]+[.][0-9]+[.][0-9]+' ||
		fail 'ожидается тег релиза vX.Y.Z' 'expected a release tag in the form vX.Y.Z' '发布标签应为 vX.Y.Z 格式'
}

fetch_binary() {
	case "$(uname -m)" in
		x86_64|amd64) arch=amd64 ;;
		aarch64|arm64) arch=arm64 ;;
		*) fail 'поддерживаются Linux amd64 и arm64' 'supported platforms are Linux amd64 and arm64' '支持 Linux amd64 和 arm64' ;;
	esac
	asset=retriever-linux-$arch
	tag=
	release=$repo/releases/latest/download
	if [ -n "$mirror" ]; then
		release=${mirror%/}
		case "$release" in
			*[[:space:]]*|*'@'*|*'?'*|*'#'*|*\\*) fail 'нужен URL зеркала без пароля, параметров и фрагмента' \
				'the mirror URL must not include a password, query or fragment' \
				'镜像地址不能包含密码、查询参数或片段' ;;
		esac
		printf '%s\n' "$release" | grep -Eq '^https://([[:alnum:]._-]+|\[[[:xdigit:]:.]+\])(:[0-9]+)?/' ||
			fail 'нужен HTTPS URL каталога релиза на зеркале' \
				'provide the HTTPS URL of the release directory on the mirror' \
				'请提供镜像上发布目录的 HTTPS 地址'
		tag=${release##*/}
		release_tag "$tag"
	elif command -v cosign >/dev/null; then
		# Файлы и identity должны относиться к одному и тому же тегу.
		url=$(curl -qfsSL --proto '=https' "$repo/releases/latest" -o /dev/null --write-out '%{url_effective}')
		tag=${url#"$repo/releases/tag/"}
		[ "$url" = "$repo/releases/tag/$tag" ] || fail 'неожиданный адрес последнего релиза' \
			'unexpected URL for the latest release' \
			'最新版本的地址不符合预期'
		release_tag "$tag"
		release=$repo/releases/download/$tag
	fi
	download "$release/SHA256SUMS" "$tmp/SHA256SUMS"
	download "$release/$asset" "$tmp/new"
	checksum=$(awk -v file="$asset" '$2 == file { print $1 }' "$tmp/SHA256SUMS")
	[ "${#checksum}" = 64 ] || fail "не найдена контрольная сумма $asset" "checksum not found for $asset" "找不到 $asset 的校验和"
	actual=$(sha256sum "$tmp/new")
	[ "${actual%% *}" = "$checksum" ] || fail "не совпадает SHA-256 для $asset" "SHA-256 mismatch for $asset" "$asset 的 SHA-256 不匹配"
	if command -v cosign >/dev/null; then
		download "$release/$asset.sigstore.json" "$tmp/$asset.sigstore.json"
		cosign verify-blob --bundle "$tmp/$asset.sigstore.json" \
			--certificate-identity "$repo/.github/workflows/build.yml@refs/tags/$tag" \
			--certificate-oidc-issuer https://token.actions.githubusercontent.com \
			"$tmp/new" || fail "не удалось проверить подпись $asset для $tag" \
				"could not verify the signature of $asset for $tag" \
				"无法验证 $tag 中 $asset 的签名"
	else
		message 'Предупреждение: Cosign не найден, проверена только SHA-256. Подпись издателя не проверена.' \
			'Warning: Cosign not found. Only SHA-256 was checked. The publisher signature was not verified.' \
			'警告：未找到 Cosign。仅检查了 SHA-256，未验证发布者签名。' >&2
	fi
}

check_unit() {
	[ ! -L "$file" ] || fail "$file — символическая ссылка" "$file is a symbolic link" "$file 是符号链接"
	if [ -e "$file" ]; then
		grep -qx '# Managed by Retriever' "$file" || fail "неизвестный файл $file" "unrecognized file $file" "无法识别文件 $file"
	fi
}

# .instances сохраняется после удаления вместе с настройками. Сам по себе
# этот файл не доказывает, что текущий бинарник установлен Retriever.
check_binary() {
	[ -e "$bin" ] || return 0
	[ -f "$bin" ] || fail "$bin не обычный файл" "$bin is not a regular file" "$bin 不是普通文件"
	if [ -f "$marker" ]; then
		actual=$(sha256sum "$bin")
		[ "${actual%% *}" = "$(cat "$marker")" ] || fail "$bin изменён вне установщика" \
			"$bin was modified outside the installer" \
			"$bin 已被安装程序以外的程序修改"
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
			fail "$bin уже существует, принадлежность Retriever не подтверждена" \
				"$bin already exists and could not be identified as a Retriever installation" \
				"$bin 已存在，无法确认是否属于 Retriever"
		)
	else
		[ "$local_bin" = "$bin" ] || fail "$bin уже существует" "$bin already exists" "$bin 已存在"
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
		message "Для проверки $unit используется окружение установщика. Нужны те же переменные, что у службы." \
			"Checking $unit with the installer environment. It must have the same variables as the service." \
			"将使用安装程序的环境检查 $unit。环境变量必须与服务一致。" >&2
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
		message 'Возвращаю предыдущий бинарник Retriever' 'Restoring the previous Retriever binary' '正在还原之前的 Retriever 可执行文件' >&2
		mv -f "$tmp/prev" "$bin" || fail "не удалось вернуть $bin, резервная копия в $tmp/prev" \
			"could not restore $bin, backup at $tmp/prev" \
			"无法还原 $bin，备份位于 $tmp/prev"
		mark_binary
		for old in $running; do
			instance_paths "$old"
			control restart || message "Проверь службу $unit" "Check service $unit" "请检查服务 $unit" >&2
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

prepare_terminal() {
	[ -t 0 ] && [ -t 1 ] || return 1
	# При curl | sudo sh терминалом PTY сначала может управлять монитор sudo.
	# Запрашиваем его для самой оболочки, пока у неё ещё нет дочернего мастера.
	[ -r /proc/$$/stat ] || return 0
	read -r _ _ _ parent group session _ foreground _ </proc/$$/stat || return 1
	[ "$group" = "$foreground" ] && return 0
	[ -n "${SUDO_COMMAND:-}" ] && [ "$group" = "$$" ] &&
		[ "$parent" = "$session" ] && [ "$foreground" = "$parent" ] &&
		[ "$(cat "/proc/$parent/comm")" = sudo ] || return 1
	kill -TTIN "$$" || return 1
	read -r _ _ _ _ group _ _ foreground _ </proc/$$/stat && [ "$group" = "$foreground" ]
}

interactive_setup() {
	if [ -f "$conf" ]; then
		cp -p "$conf" "$tmp/original"
		if [ -f "$conf.retr.bak" ] && [ ! -L "$conf.retr.bak" ]; then
			cp -p "$conf.retr.bak" "$tmp/backup"
		fi
	fi
	message 'Открывается мастер настройки. Для отмены нажмите Esc.' \
		'Opening the setup wizard. Press Esc to cancel.' \
		'正在打开配置向导。按 Esc 取消安装。' >&2
	"$candidate" setup --for-install -c "$conf" </dev/tty >/dev/tty
	[ -f "$conf" ] || fail 'мастер не создал конфигурацию' 'the wizard did not create a configuration' '向导未创建配置'
	if [ ! -f "$tmp/original" ] || ! cmp -s "$tmp/original" "$conf"; then
		: > "$tmp/edited"
	fi
}

install_service() {
	check_unit
	[ ! -L "$conf" ] || fail "$conf — символическая ссылка" "$conf is a symbolic link" "$conf 是符号链接"
	[ ! -L "$work" ] || fail "$work — символическая ссылка" "$work is a symbolic link" "$work 是符号链接"
	[ ! -e "$conf" ] || [ -f "$conf" ] || fail "$conf не обычный файл" "$conf is not a regular file" "$conf 不是普通文件"
	[ ! -e "$work" ] || [ -d "$work" ] || fail "$work не каталог" "$work is not a directory" "$work 不是目录"
	if [ ! -f "$conf" ] && [ "$name" != config ] && [ "$interactive" = no ]; then
		fail "подготовь $conf с отдельным портом до установки экземпляра" \
			"configure a separate port in $conf before installing the instance" \
			"安装实例前，请在 $conf 中配置单独的端口"
	fi
	if [ ! -f "$bin" ]; then
		if [ -n "$local_bin" ]; then
			cp "$local_bin" "$tmp/new"
		else
			message 'Загрузка и проверка Retriever…' 'Downloading and verifying Retriever…' '正在下载并验证 Retriever…' >&2
			fetch_binary
		fi
	fi
	: > "$tmp/preflight"
	if [ ! -f "$list" ]; then
		if id -u retriever >/dev/null 2>&1; then
			fail 'пользователь retriever уже существует' 'user retriever already exists' '用户 retriever 已存在'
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
	message 'Проверка конфигурации…' 'Checking configuration…' '正在检查配置…' >&2
	check_config "$candidate"
	rm "$tmp/preflight"
	if [ "$candidate" != "$bin" ]; then mv "$candidate" "$bin"; fi
	mark_binary
	grep -qx "$name" "$list" 2>/dev/null || echo "$name" >> "$list"
	if [ ! -e "$link" ] && [ ! -L "$link" ]; then
		ln -s retriever "$link"
	elif [ "$(readlink "$link" || true)" != retriever ]; then
		message "$link уже занят, используй $bin" "$link is already in use, use $bin instead" "$link 已被占用，请使用 $bin" >&2
	fi
	message "Запуск службы $unit…" "Starting service $unit…" "正在启动服务 $unit…" >&2
	write_service
	control enable
	restart_service || fail "служба $unit не запустилась, см. журнал" \
		"service $unit failed to start, check the logs" \
		"服务 $unit 启动失败，请检查日志"
	echo "Retriever: $unit, $conf"
}

update_binary() {
	if [ -n "$local_bin" ]; then
		if [ ! -f "$local_bin" ] || [ ! -s "$local_bin" ] || [ -L "$local_bin" ]; then
			fail 'для --from нужен обычный непустой файл' '--from requires a nonempty regular file' '--from 需要非空的普通文件'
		fi
		cp -- "$local_bin" "$tmp/new"
	else
		fetch_binary
	fi
	chmod 755 "$tmp/new"
	# Проверяем и при остановленных экземплярах. Пользователь службы нужен до любой замены.
	# shellcheck disable=SC2016
	version=$(as_service no -c 'exec "$1" version' retriever-version "$tmp/new") ||
		fail 'новый бинарник не запускается' 'the new binary failed to start' '新的可执行文件无法启动'
	case "$version" in *[[:cntrl:]]*) fail 'некорректная версия Retriever' 'invalid Retriever version' 'Retriever 版本无效' ;; esac
	printf '%s\n' "$version" | grep -Eq '^retriever [0-9]+[.][0-9]+[.][0-9]+([+-][A-Za-z0-9.+-]+)?$' ||
		fail 'файл не сообщает версию Retriever' 'the file does not report a Retriever version' '此文件未提供 Retriever 版本信息'
	if [ -n "$mirror" ]; then
		[ "$version" = "retriever ${tag#v}" ] || fail 'версия бинарника не соответствует тегу зеркала' \
			'the binary version does not match the mirror tag' \
			'可执行文件版本与镜像标签不匹配'
	fi
	if [ -n "$expected" ] || [ -z "$local_bin$mirror" ]; then
		# shellcheck disable=SC2016
		current=$(as_service no -c 'exec "$1" version' retriever-version "$bin") || fail 'не удалось проверить установленную версию' \
			'could not check the installed version' \
			'无法检查已安装的版本'
		if [ -n "$expected" ]; then
			[ "$current" = "retriever $expected" ] || fail 'установленная версия изменилась, повторите проверку' \
				'the installed version changed, check again' \
				'已安装的版本已更改，请重新检查'
			[ "$version" = "retriever $target_version" ] || fail 'версия бинарника не соответствует выпуску' \
				'the binary version does not match the release' \
				'可执行文件版本与发布版本不匹配'
		fi
		# В самостоятельном скрипте также исключаем повторную установку и понижение.
		printf '%s\n' "$current" "$version" | grep -Eqv '^retriever [0-9]+[.][0-9]+[.][0-9]+$' &&
			fail 'для автоматического обновления нужны стабильные версии' 'automatic updates require stable versions' '自动更新需要稳定版'
		if ! awk -v old="${current#retriever }" -v new="${version#retriever }" 'BEGIN {
			split(old, a, "[.]"); split(new, b, "[.]")
			for (i = 1; i <= 3; i++) {
				if (a[i] + 0 != b[i] + 0) exit !(b[i] + 0 > a[i] + 0)
			}
			exit 1
		}'; then
			message "Нет более новой версии. Установлен $current" "No newer release. Installed $current" "没有更新的版本。已安装 $current"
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
				*) [ ! -f "$file" ] || fail "не удалось определить состояние службы $unit" \
					"could not determine the status of service $unit" \
					"无法确定服务 $unit 的状态" ;;
			esac
		fi
	done < "$list"
	ln "$bin" "$tmp/prev"
	mv -f "$tmp/new" "$bin"
	mark_binary
	for id in $running; do
		instance_paths "$id"
		restart_service || fail "ошибка запуска $unit после обновления" "$unit failed to start after the update" "更新后 $unit 启动失败"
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
				[ "$command" = install ] || fail '--interactive допустим только при установке' \
					'--interactive is only valid for installation' \
					'--interactive 仅适用于安装'
				interactive=yes ;;
			--instance)
				case "$command" in update|uninstall) fail "$command затрагивает все экземпляры" \
					"$command affects all instances" \
					"$command 会影响所有实例" ;; esac
				instance=${2:?$(message 'не задано имя экземпляра' 'missing instance name' '缺少实例名称')}
				[ "$instance" != config ] || fail 'имя config зарезервировано' 'the name config is reserved' 'config 是保留名称'
				shift ;;
			--purge)
				[ "$command" = uninstall ] || fail '--purge допустим только при удалении' \
					'--purge is only valid for uninstallation' \
					'--purge 仅适用于卸载'
				purge=yes ;;
			--expected)
				[ "$command" = update ] || fail 'неожиданный параметр' 'unexpected option' '意外的选项'
				expected=${2:?}
				target_version=${3:?}
				shift 2 ;;
			--from)
				case "$command" in install|update) ;; *) fail '--from допустим только при установке или обновлении' \
					'--from is only valid for installation or update' \
					'--from 仅适用于安装或更新' ;; esac
				[ -z "$local_bin$mirror" ] || fail 'нужен один источник бинарника' 'specify a single source for the binary' '请为可执行文件指定一个来源'
				local_bin=${2:?$(message 'не указан путь к бинарнику' 'missing path to the binary' '缺少可执行文件路径')}
				shift ;;
			--mirror)
				[ "$command" = update ] || fail '--mirror допустим только при обновлении' \
					'--mirror is only valid for updates' \
					'--mirror 仅适用于更新'
				[ -z "$local_bin$mirror" ] || fail 'нужен один источник бинарника' 'specify a single source for the binary' '请为可执行文件指定一个来源'
				mirror=${2:?$(message 'не указан URL каталога релиза' 'missing release directory URL' '缺少发布目录地址')}
				shift ;;
			--netrc-file)
				[ -z "$netrc" ] || fail 'повторный --netrc-file' 'duplicate --netrc-file' '重复指定 --netrc-file'
				netrc=${2:?$(message 'не указан путь к файлу netrc' 'missing path to the netrc file' '缺少 netrc 文件路径')}
				shift ;;
			*) fail "неизвестный параметр $1" "unknown option $1" "未知选项 $1" ;;
		esac
		shift
	done
	if [ -n "$netrc" ]; then
		[ -n "$mirror" ] || fail '--netrc-file требует --mirror' '--netrc-file requires --mirror' '--netrc-file 需要 --mirror'
		if [ "$netrc" = - ] || [ ! -f "$netrc" ] || [ ! -r "$netrc" ]; then
			fail 'нужен доступный файл netrc' 'a readable netrc file is required' '需要可读的 netrc 文件'
		fi
	fi
	if [ -d /run/systemd/system ]; then
		init=systemd
	elif command -v rc-service >/dev/null; then
		init=openrc
	else
		fail 'требуется systemd или OpenRC' 'systemd or OpenRC is required' '需要 systemd 或 OpenRC'
	fi
	instance_paths "$instance"
	case "$command" in
		start|stop|restart|status|enable|disable|logs) control "$command"; return ;;
		install|update|uninstall) ;;
		*) fail "неизвестная команда $command" "unknown command $command" "未知命令 $command" ;;
	esac
	[ "$(id -u)" = 0 ] || fail 'требуются права root' 'root privileges required' '需要 root 权限'
	if [ "$interactive" = yes ]; then
		prepare_terminal 2>/dev/null </dev/tty >/dev/tty ||
			fail 'мастеру нужен доступ к терминалу. Повторите команду в интерактивном сеансе (ssh -t)' \
				'the wizard needs terminal access. Run the command in an interactive session (ssh -t)' \
				'配置向导需要访问终端。请在交互式会话（ssh -t）中重新运行命令'
	fi
	for path in "$etc" "$list" "$data" "$bin" "$marker"; do
		[ ! -L "$path" ] || fail "$path — символическая ссылка" "$path is a symbolic link" "$path 是符号链接"
	done
	if [ ! -f "$list" ]; then
		[ "$command" = install ] || fail 'Retriever не установлен' 'Retriever is not installed' '尚未安装 Retriever'
	elif [ "$command" = update ] && [ ! -x "$bin" ]; then
		fail 'Retriever не установлен' 'Retriever is not installed' '尚未安装 Retriever'
	fi
	if [ "$command" = update ]; then
		# Список экземпляров при обновлении сохраняет inode. Блокировка живёт до выхода
		# установщика, включая откат. Дочерние процессы не должны наследовать дескриптор.
		exec 9< "$list"
		if command -v flock >/dev/null; then
			flock -n 9 || fail 'обновление уже выполняется или блокировка недоступна' \
				'an update is already running or the lock is unavailable' \
				'正在更新或无法获取锁'
		elif command -v busybox >/dev/null && busybox --list | grep -qx flock; then
			busybox flock -n 9 || fail 'обновление уже выполняется или блокировка недоступна' \
				'an update is already running or the lock is unavailable' \
				'正在更新或无法获取锁'
		else
			fail 'для обновления требуется flock из util-linux или BusyBox' \
				'updates require flock from util-linux or BusyBox' \
				'更新需要 util-linux 或 BusyBox 提供的 flock'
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
