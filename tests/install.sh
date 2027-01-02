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
mknod "$root/dev/tty" c 5 0
cp "$(command -v busybox)" "$root/bin/busybox"
cp install.sh "$root/"
printf 'root:x:0:0::/:/bin/sh\n' > "$root/etc/passwd"
printf 'root:x:0:\n' > "$root/etc/group"
chroot "$root" /bin/busybox --install -s /bin
if [ "$#" -gt 0 ]; then
	cp "$1" "$root/cli"
	chmod 755 "$root/cli"
fi
# В Ubuntu пакет busybox-static собран без flock.
if [ ! -x "$root/bin/flock" ]; then
	cp "$(command -v flock)" "$root/bin/flock"
	ldd "$root/bin/flock" | awk '/\// { for(i=1;i<=NF;i++) if($i~/^\//) print $i }' | while read -r lib; do
		mkdir -p "$root$(dirname "$lib")"
		cp "$lib" "$root$lib"
	done
fi

cat > "$root/bin/fake" <<'STUB'
#!/bin/sh
set -eu
tool=${0##*/}
echo "$tool $*" >> /log
if [ -f /race ] && { [ "$1" = restart ] || [ "${2:-}" = restart ]; }; then
	rm /race
	if sh /install.sh update --from /saved-update 2>/race-result; then exit 1; fi
fi
case "$tool" in
	sleep) ;;
	curl)
		[ "$1 $2 $3" = "-qfsSL --proto =https" ]
		if [ "$4" = https://github.com/nikoano/retriever/releases/latest ]; then
			[ "$5 $6 $7 $8" = '-o /dev/null --write-out %{url_effective}' ]
			cat /release-url
			exit 0
		fi
		[ "$7 $8 $9" = "--globoff --proto-redir =https" ]
		if [ -f /expect-netrc ]; then
			[ "$#" = 13 ]
			[ "${10}" = --netrc-file ]
			[ "${11}" = '/mirror auth' ]
			[ "${12} ${13}" = '--max-redirs 0' ]
		else
			[ "$#" = 9 ]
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
			is-active)
				[ -f "/etc/systemd/system/$3" ] || exit 4
				[ ! -e /status-error ] || exit 1
				[ -e "/run/$3" ] || exit 3 ;;
			disable) if [ "$2" = --now ]; then rm -f "/run/$3"; fi ;;
		esac ;;
	rc-service)
		case "$2" in
			restart|start) ! grep -q '^bad-start' /usr/local/bin/retriever && touch "/run/$1" ;;
			stop) rm -f "/run/$1" ;;
			status)
				[ -f "/etc/init.d/$1" ] && [ ! -e /status-error ] || exit 1
				[ -e "/run/$1" ] || exit 3 ;;
		esac ;;
	rc-update)
		case "$1" in
			add) ln -sf "/etc/init.d/$2" "/etc/runlevels/default/$2" ;;
			del) rm "/etc/runlevels/default/$2" ;;
		esac ;;
esac
STUB
chmod 755 "$root/bin/fake"

# Без терминала установка останавливается до загрузки и создания пользователя.
mkdir -p "$root/run/systemd/system"
if setsid -w chroot "$root" /bin/sh /install.sh install -i 2>"$root/error"; then exit 1; fi
grep -Fq 'ssh -t' "$root/error"
test ! -e "$root/log"

# У sudo собственный PTY. Проверяем группу до первого обращения мастера к терминалу.
sed -n '/^prepare_terminal() {$/,/^}$/p' install.sh > "$root/terminal"
cat >> "$root/terminal" <<'EOF'
prepare_terminal </dev/tty >/dev/tty
read -r _ _ _ _ group _ _ foreground _ </proc/$$/stat
test "$group" = "$foreground"
EOF
cd "$root"
timeout 10 script -qec 'cat terminal | sudo -n sh -es -- install -i' /dev/null </dev/null

cat > "$root/test" <<'TEST'
export LC_ALL=C
cd /bin
for app in sleep curl systemctl useradd userdel addgroup adduser deluser rc-service rc-update; do
	ln -sf fake "$app"
done
cd /
check_locale() {
	if LC_ALL=$1 LC_MESSAGES=$2 LANG=$3 sh /install.sh start --unexpected 2>/language; then exit 1; fi
	grep -Fxq "retriever: $4 --unexpected" /language
}
check_locale zh_CN.UTF-8 en ru '未知选项'
check_locale '' EN-us zh 'unknown option'
check_locale '' '' en_US.UTF-8 'unknown option'
check_locale ru_RU.UTF-8 en zh 'неизвестный параметр'
check_locale C zh en 'неизвестный параметр'
check_locale '' '' '' 'неизвестный параметр'
if LC_ALL=zh-Hans sh /install.sh start --instance 2>/language; then exit 1; fi
grep -Fq '缺少实例名称' /language
cat > /artifact <<'EOF'
#!/bin/sh
set -eu
if [ "$1" = setup ]; then
	[ -t 0 ] && [ -t 1 ] || exit 1
	[ "$(id -u)" = 0 ]
	[ "$2 $3" = "--for-install -c" ]
	[ ! -f /cancel ] || exit 1
	echo "wizard $4" >> /log
	if [ -f "$4" ]; then echo "copy" > "$4.retr.bak"; fi
	cat /draft > "$4"
	exit 0
fi
[ "$(id -u)" = 381 ]
if [ "$1" = version ]; then
	test -z "${RETR_MIRROR__AUTH__PASSWORD:-}"
	echo 'retriever 1.2.3'
	exit 0
fi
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
candidate_unchanged() {
	cmp /saved-update /usr/local/bin/retriever
	sum=$(sha256sum /saved-update)
	test "${sum%% *}" = "$(cat /etc/retriever/.binary-sha256)"
}
reject_update() {
	if sh /install.sh update "$@"; then exit 1; fi
	candidate_unchanged
}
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
	# Тот же релиз и более старый кандидат оставляют прежний бинарник и службу на месте.
	: > /log
	LC_ALL=en sh /install.sh update >/language
	grep -Fxq 'No newer release. Installed retriever 1.2.3' /language
	cmp /signed /usr/local/bin/retriever
	sed -i 's/retriever 1.2.3/retriever 1.2.2/' /artifact
	rm /bin/cosign
	sh /install.sh update
	cmp /signed /usr/local/bin/retriever
	if grep -q restart /log; then exit 1; fi
	sh /install.sh update --from /artifact
	cp /artifact /saved-update
	ln -s fake /bin/cosign
	sed -i 's/retriever 1.2.2/retriever 1.2.3/' /artifact
	reject_update --from /artifact --expected 1.2.1 1.2.3
	reject_update --from /artifact --expected 1.2.2 1.2.4
	sh /install.sh update --from /artifact --expected 1.2.2 1.2.3
	cmp /artifact /usr/local/bin/retriever
	# Собственный маршрут GitHub Releases. Ожидается исходная identity workflow.
	mirror=https://mirror.example.org/nikoano/retriever/releases/download/v1.2.3
	cp /usr/local/bin/retriever /saved-update
	: > /log
	for invalid in http://mirror.example.org/v1.2.3 https://user:secret@example.org/v1.2.3 \
		https:///v1.2.3 https://example.org/latest 'https://example.org/v1.2.3?token=hidden' \
		'https://example.org/tag#abc/v1.2.3'; do
		reject_update --mirror "$invalid"
	done
	reject_update --mirror "$mirror" --from /artifact
	reject_update --from /artifact --mirror "$mirror"
	reject_update --mirror "$mirror" --mirror "$mirror"
	reject_update --mirror "$mirror" --netrc-file /missing
	reject_update --netrc-file /artifact
	test ! -s /log
	for error in no-bundle bad-signature corrupt; do
		touch "/$error"
		reject_update --mirror "$mirror"
		rm "/$error"
	done
	: > /log
	touch /expect-netrc
	echo 'machine mirror.example.org login reader password mirror-secret' > '/mirror auth'
	echo '# signed mirror' >> /artifact
	sh /install.sh update --mirror "$mirror/" --netrc-file '/mirror auth'
	cmp /artifact /usr/local/bin/retriever
	test "$(grep -c '^curl ' /log)" = 3
	test "$(grep '^curl ' /log | grep -Fc "$mirror/")" = 3
	if grep '^curl ' /log | grep -Eq 'github.com|mirror-secret'; then exit 1; fi
	rm /expect-netrc '/mirror auth'

	# Без сетевых обращений, даже при наличии Cosign. Путь может содержать пробелы.
	: > /log
	touch /bad-signature
	cp /usr/local/bin/retriever /saved-update
	cp /artifact '/local update'
	echo '# local' >> '/local update'
	chmod 600 '/local update'
	ln -s '/local update' /alias
	touch /empty
	reject_update --from /missing
	reject_update --from /empty
	reject_update --from /alias
	reject_update --from /etc
	reject_update --from /artifact --from /artifact
	sh /install.sh stop
	printf '%s\n' '#!/bin/sh' 'echo hello' > /foreign
	reject_update --from /foreign
	printf '%s\n' '#!/bin/sh' 'echo retriever 1.0.0' 'echo hello' > /foreign
	reject_update --from /foreign
	rm /foreign
	sh /install.sh update --from '/local update'
	test ! -e "/run/$main"
	cmp '/local update' /usr/local/bin/retriever
	sh /install.sh start
	cp '/local update' /saved-update
	touch /status-error
	echo '# status' >> '/local update'
	reject_update --from '/local update'
	rm /status-error
	echo 'bad-start' >> '/local update'
	instances=$(stat -c '%d:%i' /etc/retriever/.instances)
	touch /race
	reject_update --from '/local update'
	grep -q 'обновление уже выполняется' /race-result
	rm /race-result
	test "$(stat -c '%d:%i' /etc/retriever/.instances)" = "$instances"
	test -e "/run/$main"
	if grep -Eq '^(curl|cosign) ' /log; then exit 1; fi
	# Сбой между заменой файла и запуском службы тоже должен восстанавливать версию.
	sed -i '/^bad-start/d' '/local update'
	echo '# next' >> '/local update'
	sed '/^mark_binary() {/a\
		if [ ! -f /failed-once ]; then touch /failed-once; return 1; fi' /install.sh > /fault.sh
	if sh /fault.sh update --from '/local update'; then exit 1; fi
	candidate_unchanged
	test -f /failed-once
	test -e "/run/$main"
	rm /fault.sh /failed-once /empty /alias '/local update' /saved-update
	sh /install.sh uninstall --purge
	sh /install.sh install --from /artifact
	sh /install.sh uninstall --purge
	rm /bad-signature /bin/cosign
	: > /log

	# Первую установку можно отменить без публикации бинарника и создания службы.
	touch /cancel
	if sh /install.sh install -i --from /artifact; then exit 1; fi
	test ! -e /usr/local/bin/retriever
	test ! -e /etc/retriever
	test ! -e "$unit"
	rm /cancel
	echo invalid > /draft
	if sh /install.sh install -i; then exit 1; fi
	test ! -e /etc/retriever/config.yaml
	echo main > /draft
	cat /install.sh | sh -s -- install -i 2>/progress
	grep -Fq 'Загрузка и проверка Retriever' /progress
	grep -Fq 'Esc' /progress
	grep -Fq 'Проверка конфигурации' /progress
	grep -Fq 'Запуск службы' /progress
	grep -qx 'wizard /etc/retriever/config.yaml' /log
	grep -qx main /etc/retriever/config.yaml
	test "$(stat -c '%u:%g %a' /etc/retriever/config.yaml)" = '0:381 640'
	echo named > /draft
	sh /install.sh install --instance test --interactive
	grep -qx named /etc/retriever/test.yaml
	echo invalid > /draft
	echo backup > /etc/retriever/test.yaml.retr.bak
	if sh /install.sh install -i --instance test; then exit 1; fi
	grep -qx named /etc/retriever/test.yaml
	grep -qx backup /etc/retriever/test.yaml.retr.bak
	test "$(stat -c '%u:%g %a' /etc/retriever/test.yaml)" = '0:381 640'
	if sh /install.sh start -i; then exit 1; fi
	printf '# Retriever rollback SHA-256 %064d\n' 0 > /etc/retriever/test.yaml.retr.bak
	sh /install.sh uninstall --purge
	test ! -e /etc/retriever
	rm /draft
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
	LC_ALL=zh_CN.UTF-8 sh /install.sh install 2>/warning
	grep -q 'Cosign.*SHA-256' /warning
	grep -Fq '未验证发布者签名' /warning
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
			eerror() { reported=$1; }
			LC_ALL=en_US.UTF-8
			if status; then exit 1; else test "$?" = 32; fi
			test "$reported" = "Retriever exited, check $error_log"
			LC_ALL=zh-Hans
			if status; then exit 1; else test "$?" = 32; fi
			test "$reported" = "Retriever 进程已退出，请检查 $error_log"
		)
	fi
	sh /install.sh stop --instance test
	test ! -e "/run/$named"
	# Предыдущие версии устанавливали службу без контрольной суммы бинарника.
	sed 's/retriever 1.2.3/retriever 1.1.12/' /artifact > /old
	sh /install.sh update --from /old
	rm /etc/retriever/.binary-sha256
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
	# Без Cosign остаются обязательными SHA-256 и сверка номера версии с каталогом.
	cp /usr/local/bin/retriever /saved-update
	reject_update --mirror https://mirror.example.org/v9.9.9
	touch /corrupt
	reject_update --mirror "$mirror"
	rm /corrupt
	echo invalid >> /etc/retriever/config.yaml
	reject_update --from /artifact
	reject_update --mirror "$mirror"
	sed -i '/^invalid/d' /etc/retriever/config.yaml
	echo 'bad-start' >> /artifact
	reject_update --mirror "$mirror"
	sed -i '/^bad-start/d' /artifact
	echo '# mirror' >> /artifact
	sh /install.sh update --mirror "$mirror" 2>/warning
	grep -q 'Cosign.*SHA-256' /warning
	cmp /artifact /usr/local/bin/retriever
	test ! -e "/run/$named"
	test -e "/run/$main"
	rm /saved-update
	grep -qx custom /etc/retriever/test.yaml
	touch /var/lib/retriever/config/existing
	if [ "$init" = systemd ]; then
		mkdir "$unit.d"
	else
		mkdir -p /etc/conf.d
		touch /etc/conf.d/retriever
	fi
	touch /expect-env
	RETR_MIRROR__AUTH__PASSWORD=custom sh /install.sh update --from /artifact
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
	# В списке остался именованный экземпляр, но установлен только основной.
	sh /install.sh update --from /artifact
	test ! -e "/run/$named"
	sh /install.sh uninstall --purge
	test -f /usr/local/bin/retr
	rm /usr/local/bin/retr
	test ! -e /etc/retriever
	test ! -e /var/lib/retriever
	if [ -x /cli ]; then
		: > /log
		# В chroot нет /proc/self/exe для retriever install. Бинарник задаём явно.
		sh /install.sh install --from /cli
		cmp /cli /usr/local/bin/retriever
		cp /etc/retriever/config.yaml /etc/retriever/test.yaml
		sh /install.sh install --from /cli --instance test
		/cli stop --instance test
		test ! -e "/run/$named"
		test -e "/run/$main"
		/cli update --from /cli
		test ! -e "/run/$named"
		if /cli update --from /missing; then exit 1; fi
		if grep -q '^curl ' /log; then exit 1; fi
		touch /expect-netrc '/mirror auth'
		/cli update --mirror "$mirror" --netrc-file '/mirror auth'
		cmp /artifact /usr/local/bin/retriever
		rm /expect-netrc '/mirror auth'
		/cli uninstall --purge
		test ! -e /etc/retriever
		test ! -e /usr/local/bin/retriever
	fi
	echo "$init OK"
done
TEST
script -qec 'chroot . /bin/sh -eu /test' /dev/null </dev/null
