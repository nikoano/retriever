#!/usr/bin/env python3
"""Linux UI smoke в отдельной сети. Нужны Xvfb, xdotool, AT-SPI, python3-dbus и GNOME Keyring."""

import argparse
import json
import os
import socket
import ssl
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import dbus


ACCESSIBLE = "org.a11y.atspi.Accessible"
TEXT = "org.a11y.atspi.Text"
FOCUSED = 1 << 12  # ATSPI_STATE_FOCUSED
PROPS = "org.freedesktop.DBus.Properties"
ADDRESS = ("127.0.0.1", 1080)
USER = "reader"
PASSWORD = "fixturepassword"
READER = "testcatalogtoken12345678"


class Catalog(BaseHTTPRequestHandler):
	def log_message(self, *args):
		pass

	def do_GET(self):
		assert self.path == "/v1/services" and self.headers["Authorization"] == f"Bearer {READER}"
		self.server.calls += 1
		if self.server.proxy is None:
			self.send_error(401)
			return
		body = json.dumps({"services": [
			{"name": "home", "type": "proxy", "url": self.server.proxy},
			{"name": "repo", "type": "mirror", "url": "https://mirror.example.com"},
		]}).encode()
		self.send_response(200)
		self.send_header("Content-Type", "application/json")
		self.send_header("Content-Length", str(len(body)))
		self.end_headers()
		self.wfile.write(body)


def start_catalog():
	root = Path.home()
	cert, key = root / "ca.pem", root / "hub.key"
	subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
		"-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
		"-addext", "basicConstraints=critical,CA:FALSE", "-keyout", key, "-out", cert],
		stderr=subprocess.DEVNULL, check=True, timeout=10)
	server = HTTPServer(("127.0.0.1", 0), Catalog)
	context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
	context.load_cert_chain(cert, key)
	server.socket = context.wrap_socket(server.socket, server_side=True)
	server.calls = 0
	server.proxy = "http://localhost:3128"
	threading.Thread(target=server.serve_forever, daemon=True).start()
	return server


class Desktop:
	def __init__(self, binary, bus, args=()):
		self.bus = bus
		self.registry = self.object("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
		self.app = subprocess.Popen([binary, *args], stdin=subprocess.DEVNULL)

	def object(self, name, path):
		return self.bus.get_object(name, path, introspect=False)

	def children(self, obj):
		for child in obj.GetChildren(dbus_interface=ACCESSIBLE, timeout=1):
			yield self.object(*child)

	def controls(self):
		for app in self.children(self.registry):
			for window in self.children(app):
				if window.Get(ACCESSIBLE, "Name", dbus_interface=PROPS, timeout=1) == "Retriever Desktop":
					for item in self.children(window):
						yield str(item.Get(ACCESSIBLE, "Name", dbus_interface=PROPS, timeout=1)), item

	def wait(self, name, ready=None):
		deadline = time.monotonic() + 15
		while time.monotonic() < deadline:
			if self.app.poll() is not None:
				raise RuntimeError(f"Приложение завершилось в ожидании элемента {name}")
			try:
				for label, obj in self.controls():
					if label == name and (ready is None or ready(obj)):
						return obj
			except dbus.DBusException:
				# При смене страницы прежние узлы дерева доступности удаляются.
				pass
			time.sleep(.1)
		raise TimeoutError(f"Элемент не готов · {name}")

	def click(self, name):
		# После сохранения кнопка может уже появиться в дереве, пока контроллер ещё занят.
		for _ in range(30):
			item = self.wait(name)
			try:
				if item.DoAction(0, dbus_interface="org.a11y.atspi.Action"):
					return
			except dbus.DBusException as error:
				if error.get_dbus_name() not in ("org.freedesktop.DBus.Error.UnknownInterface", "org.freedesktop.DBus.Error.UnknownObject"):
					raise
			time.sleep(.1)
		raise TimeoutError(f"Недоступна кнопка {name}")

	def fill(self, name, value, replace=False):
		item = self.wait(name)
		# В Xvfb без оконного менеджера GrabFocus не активирует окно X11.
		subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^Retriever Desktop$",
			"windowfocus", "--sync"], check=True, timeout=5)
		assert item.GrabFocus(dbus_interface="org.a11y.atspi.Component")
		item = self.wait(name, lambda field: field.GetState(dbus_interface=ACCESSIBLE)[0] & FOCUSED)
		if replace:
			subprocess.run(["xdotool", "key", "ctrl+a"], check=True, timeout=5)
		subprocess.run(["xdotool", "type", "--", value], check=True, timeout=5)
		# Поля паролей не публикуют текст через AT-SPI.
		if TEXT in item.GetInterfaces(dbus_interface=ACCESSIBLE):
			self.wait(name, lambda field: field.GetText(0, -1, dbus_interface=TEXT) == value)

	def trial(self):
		self.click("Пробный запуск")
		self.click("Подтвердить")

	def telegram_web(self):
		self.click("Telegram WEB")
		self.fill("Домен", "proxy.example.org")
		self.fill("Имя ключа", "laptop", replace=True)
		self.fill("Адрес и порт", "127.0.0.1:28443", replace=True)
		self.click("Свои файлы")
		# Desktop разрешает пути от ~/.config/retriever-desktop. Для ввода
		# с клавиатуры не используем случайные символы временного HOME.
		self.fill("Файл сертификата", "../../ca.pem")
		self.fill("Файл ключа TLS", "../../hub.key")
		self.click("Открыть в редакторе")
		self.click("Сохранить")
		self.wait("Профиль сохранён")
		self.click("Профили")
		self.click("Доступы Telegram WEB · tg")
		self.wait("Ссылка и QR")
		assert not any(label == "Отключить" for label, _ in self.controls())
		self.click("Ссылка и QR")
		self.wait("Подтвердить")
		assert not any("tg://webproxy" in label for label, _ in self.controls())
		self.click("Отмена")
		self.click("Ссылка и QR")
		self.click("Подтвердить")
		self.click("Копировать ссылку")
		self.wait("Ссылка скопирована. После переноса очистите буфер обмена и его историю.")
		self.click("Назад")
		self.click("Запустить")
		self.wait("Профиль запущен")
		self.click("Доступы Telegram WEB · tg")
		self.click("Отключить")
		self.click("Подтвердить")
		self.wait("Включить")
		self.click("Настройки")
		self.click("English")
		self.click("Profiles")
		self.click("Telegram WEB access · tg")
		self.wait("Telegram WEB access disabled until Retriever restarts")
		self.click("Enable")
		self.click("Confirm")
		self.wait("Telegram WEB access enabled")
		self.click("Settings")
		self.click("Русский")
		self.click("Профили")
		self.click("Доступы Telegram WEB · tg")
		self.wait("Доступ Telegram WEB включён")
		self.click("Назад")
		self.click("Остановить всё")
		self.wait("Остановлено")
		self.click("Удалить")
		self.click("Подтвердить")
		self.wait("Профиль удалён")

	def verify(self):
		self.wait("Остановить всё")
		self.click("Обзор")
		self.wait("Копировать адрес")
		for name, obj in self.controls():
			assert PASSWORD not in name
			assert name != "YAML"
		with socket.socket() as dest, socket.create_connection(ADDRESS, timeout=4) as proxy:
			dest.bind(("127.0.0.1", 0))
			dest.listen()
			dest.settimeout(4)
			dispatch = proxy.makefile("rb")
			proxy.sendall(b"\x05\x01\x02")
			assert dispatch.read(2) == b"\x05\x02"
			proxy.sendall(bytes([1, len(USER)]) + USER.encode() + bytes([len(PASSWORD)]) + PASSWORD.encode())
			assert dispatch.read(2) == b"\x01\x00"
			proxy.sendall(b"\x05\x01\x00\x01\x7f\x00\x00\x01" + dest.getsockname()[1].to_bytes(2))
			assert dispatch.read(4) == b"\x05\x00\x00\x01"
			dispatch.read(6)
			with dest.accept()[0] as peer:
				peer.settimeout(4)
				proxy.sendall(b"ping")
				assert peer.recv(4, socket.MSG_WAITALL) == b"ping"
				peer.sendall(b"pong")
				assert dispatch.read(4) == b"pong"
			dispatch.close()
		self.click("Статистика")
		for item in ("24 ч", "Соединения", "1 ч", "RSS", "5 мин", "CPU", "1 мин", "Трафик"):
			self.click(item)
		self.click("Обзор")
		self.click("Остановить всё")
		self.wait("Остановлено")
		with socket.socket() as probe:
			assert probe.connect_ex(ADDRESS) != 0

	def create(self):
		self.click("Локальный прокси")
		self.fill("Пользователь", USER)
		self.fill("Пароль", PASSWORD)
		self.click("Открыть в редакторе")
		with socket.socket() as busy:
			busy.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
			busy.bind(ADDRESS)
			busy.listen()
			self.trial()
			self.wait("bind 127.0.0.1:1080")
			self.click("Журнал")
			self.wait("Очистить")
			self.click("Редактор YAML")
		self.trial()
		self.verify()
		self.click("Редактор YAML")
		self.wait("Пробный запуск")
		self.click("Сохранить")
		self.wait("Профиль сохранён")


def wait_files(*paths, present):
	# Сообщение об успехе могло остаться от предыдущей записи другого инструмента.
	for _ in range(100):
		if all(path.is_file() == present for path in paths):
			return
		time.sleep(.05)
	raise TimeoutError("Не завершилась запись или отмена настроек инструмента")


def stop(process):
	if process.poll() is None:
		process.terminate()
		try:
			process.wait(5)
		except subprocess.TimeoutExpired:
			process.kill()
			process.wait()


def exercise(binary):
	session = dbus.SessionBus()
	a11y = session.get_object("org.a11y.Bus", "/org/a11y/bus", introspect=False)
	a11y.Set("org.a11y.Status", "IsEnabled", dbus.Boolean(True), signature="ssv", dbus_interface=PROPS)
	bus = dbus.bus.BusConnection(a11y.GetAddress(dbus_interface="org.a11y.Bus"))
	daemon = subprocess.Popen(["gnome-keyring-daemon", "--foreground", "--unlock", "--components=secrets"],
		stdin=subprocess.PIPE)
	try:
		daemon.stdin.write(b"temporary-session")
		daemon.stdin.close()
		hub = start_catalog()
		first = Desktop(binary, bus)
		try:
			first.telegram_web()
			docker = Path.home() / ".docker" / "config.json"
			docker.parent.mkdir()
			original = '{"auths":{"company":{"auth":"secret-test"}},"proxies":{"default":{"httpProxy":"http://old"}}}'
			docker.write_text(original)
			first.click("Окружение")
			first.wait("proxies.default.httpProxy · http://old/ → Без изменений")
			first.click("Hub")
			first.fill("Адрес Hub", f"https://127.0.0.1:{hub.server_port}")
			first.fill("Свой CA (необяз.)", str(Path.home() / "ca.pem"))
			first.fill("Токен каталога", READER)
			assert hub.calls == 0
			first.click("Обновить список")
			first.click("Запомнить Hub")
			first.click("Подтвердить")
			first.wait("Каталог Hub сохранён в Desktop")
			assert hub.calls == 1 and docker.read_text() == original
			first.click("Клиенты")
			first.click("Обнаружить")
			first.click("Hub · home · http://localhost:3128")
			first.wait("proxies.default.httpProxy · http://old/ → http://localhost:3128")
			mixed = "HTTP и SOCKS5 на одном порту (mixed)"
			first.click(mixed)
			first.wait("proxies.default.allProxy · — → socks5h://localhost:3128")
			first.fill("Исключения", "localhost,192.168.0.0/16")
			first.wait("proxies.default.noProxy · — → localhost,192.168.0.0/16")
			assert all("Hub · repo" not in label for label, _ in first.controls())
			first.click("Просмотр изменений")
			first.click("Применить (3)")
			first.click("Отмена")
			assert docker.read_text() == original
			first.click("Применить (3)")
			first.click("Подтвердить")
			first.wait("Изменения записаны. Предыдущее состояние сохранено")
			data = json.loads(docker.read_text())
			assert data["auths"]["company"]["auth"] == "secret-test"
			assert data["proxies"]["default"] == {
				"httpProxy": "http://old", "httpsProxy": "http://localhost:3128",
				"allProxy": "socks5h://localhost:3128", "noProxy": "localhost,192.168.0.0/16",
			}
			first.wait("proxies.default.httpsProxy · http://localhost:3128/ → Без изменений")
			first.click("Gradle")
			# Адрес прокси есть и у Docker. Дожидаемся формы с настройками зеркала.
			first.wait("Hub · repo · https://mirror.example.com")
			first.fill("Адрес прокси", "http://localhost:312")
			first.fill("Логин прокси", USER)
			first.fill("Пароль прокси", PASSWORD)
			first.fill("Адрес прокси", "http://localhost:3128", replace=True)
			first.click("Просмотр изменений")
			first.wait("Нужны логин и пароль прокси")
			first.fill("Пароль прокси", PASSWORD)
			first.click("Просмотр изменений")
			first.wait("Применить (8)")
			assert all(PASSWORD not in label for label, _ in first.controls())
			first.click("Назад")
			assert not (Path.home() / ".gradle" / "gradle.properties").exists()
			first.click("Шаблоны")
			first.click("k3s")
			first.click("Hub · repo · https://mirror.example.com")
			first.fill("Пароль reader", PASSWORD)
			first.click("Подготовить")
			first.click("Копировать")
			first.click("Отмена")
			first.click("Назад")
			first.click("Клиенты")
			first.click("Cargo")
			# Поля зеркала есть и у Gradle. Дождёмся смены формы до захвата фокуса.
			for _ in range(50):
				time.sleep(.1)
				if "Исключения" not in {label for label, _ in first.controls()}:
					break
			first.click("Hub · repo · https://mirror.example.com")
			first.fill("Пароль reader", PASSWORD)
			first.click("Просмотр изменений")
			first.click("Применить (5)")
			first.click("Подтвердить")
			first.wait("Изменения записаны. Предыдущее состояние сохранено")
			cargo = Path.home() / ".cargo"
			wait_files(cargo / "config.toml", cargo / "credentials.toml", present=True)
			assert "mirror.example.com/cargo/" in (cargo / "config.toml").read_text()
			assert PASSWORD in (cargo / "credentials.toml").read_text()
			first.click("Откат")
			first.click("Восстановить (5)")
			first.click("Подтвердить")
			first.wait("Изменения записаны. Предыдущее состояние сохранено")
			wait_files(cargo / "config.toml", cargo / "credentials.toml", present=False)
			first.click("Мастер")
			first.create()
			first.click("Настройки")
			first.click("Автоматически подключать последний профиль")
			time.sleep(.3)
			first.click("Сохранить настройки")
			first.wait("Настройки сохранены")
		finally:
			stop(first.app)
		settings = Path(os.environ["XDG_CONFIG_HOME"]) / "retriever-desktop/settings.json"
		assert PASSWORD.encode() not in settings.read_bytes()
		assert b"secret-test" not in settings.read_bytes()
		assert READER.encode() not in settings.read_bytes()
		# Новая версия должна дождаться автоподключения, прежде чем подтверждать замену.
		stage = settings.parent / "updates" / ("stage-" + "A" * 24)
		stage.mkdir(parents=True)
		with socket.socket() as busy:
			busy.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
			busy.bind(ADDRESS)
			busy.listen()
			failed = Desktop(binary, bus, ("--desktop-restarted", stage.name))
			try:
				failed.app.wait(timeout=15)
				assert (stage / "failed").is_file() and not (stage / "ready").exists()
			finally:
				stop(failed.app)
		stage = stage.with_name("stage-" + "B" * 24)
		stage.mkdir()
		second = Desktop(binary, bus, ("--desktop-restarted", stage.name))
		try:
			second.wait("Копировать адрес")
			second.verify()
			second.click("Окружение")
			second.click("Hub")
			second.wait("Обновить список")
			assert hub.calls == 1
			hub.proxy = "http://localhost:8123"
			second.click("Обновить список")
			second.click("Клиенты")
			second.wait("Hub · home · http://localhost:8123")
			assert hub.calls == 2 and json.loads(docker.read_text()) == data
			second.click("Hub")
			hub.proxy = None
			second.click("Обновить список")
			second.wait("Hub · HTTP 401")
			second.click("Клиенты")
			second.wait("Docker CLI")
			assert not any(label.startswith("Hub · ") for label, _ in second.controls())
			second.click("Hub")
			hub.proxy = "http://localhost:8123"
			second.click("Обновить список")
			second.click("Клиенты")
			second.wait("Hub · home · http://localhost:8123")
			second.click("Hub")
			second.click("Забыть Hub")
			second.click("Подтвердить")
			second.wait("Подключение к Hub удалено из Desktop")
			second.click("Клиенты")
			second.wait("Docker CLI")
			assert not any(label.startswith("Hub · ") for label, _ in second.controls())
			assert hub.calls == 4 and json.loads(docker.read_text()) == data
			second.click("Откат")
			second.click("Восстановить (3)")
			second.click("Подтвердить")
			second.wait("Изменения записаны. Предыдущее состояние сохранено")
			assert docker.read_text() == original
			assert (stage / "ready").is_file() and not (stage / "failed").exists()
		finally:
			stop(second.app)
		hub.shutdown()
		hub.server_close()
		print("Desktop OK · доступы Telegram WEB, каталог Hub, шаблон k3s, Cargo, выборочная запись Docker, скрытие пароля, откат, профиль, SOCKS5, графики, остановка, сохранение, автозапуск, отказ и подтверждение обновления")
	finally:
		stop(daemon)


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("binary", type=Path)
	binary = parser.parse_args().binary.resolve(strict=True)
	if {name for _, name in socket.if_nameindex()} != {"lo"}:
		parser.error("Требуется отдельное сетевое пространство только с loopback")
	with tempfile.TemporaryDirectory() as home:
		env = {k: os.environ[k] for k in ("PATH", "LD_LIBRARY_PATH", "VK_ICD_FILENAMES", "LANG", "XDG_DATA_DIRS") if k in os.environ}
		env.update(HOME=home, XDG_RUNTIME_DIR=home, XDG_CONFIG_HOME=home + "/.config", GSETTINGS_BACKEND="memory")
		subprocess.run(["dbus-run-session", "--", "xvfb-run", "-a", "-s", "-screen 0 1366x910x24",
			sys.executable, "-B", "-c", "import gui,sys; gui.exercise(sys.argv[1])", binary],
			env=env, cwd=Path(__file__).parent, check=True, timeout=120)


if __name__ == "__main__":
	main()
