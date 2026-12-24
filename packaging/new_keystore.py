#!/usr/bin/env python3
"""Разовое создание локального ключа подписи Retriever для Android."""

import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile


DIRECTORY = Path(__file__).resolve().parent
KEYSTORE = DIRECTORY / "retriever.p12"
CONFIG = DIRECTORY / "android.env"


def main():
	if any(path.exists() or path.is_symlink() for path in (KEYSTORE, CONFIG)):
		sys.exit("Уже есть retriever.p12 или android.env. Для обновлений нужна исходная пара файлов.")

	executable = "keytool.exe" if os.name == "nt" else "keytool"
	home = os.environ.get("JAVA_HOME")
	keytool = Path(home) / "bin" / executable if home else None
	if not keytool or not keytool.is_file():
		keytool = shutil.which(executable)
	if not keytool:
		sys.exit("Для keytool нужен JDK в JAVA_HOME или PATH.")

	if os.name != "nt":
		os.umask(0o077)
	password = secrets.token_urlsafe(32)
	with tempfile.TemporaryDirectory() as tmp:
		store = Path(tmp) / KEYSTORE.name
		subprocess.run([
			keytool, "-genkeypair", "-keystore", store, "-storetype", "PKCS12",
			"-alias", "retriever", "-keyalg", "RSA", "-keysize", "4096", "-validity", "18250",
			"-dname", "CN=Retriever", "-storepass:env", "ANDROID_KEYSTORE_PASSWORD",
		], env={**os.environ, "ANDROID_KEYSTORE_PASSWORD": password}, check=True)
		with KEYSTORE.open("xb") as target:
			target.write(store.read_bytes())
		try:
			with CONFIG.open("x", encoding="utf-8", newline="\n") as config:
				config.write(f"ANDROID_KEYSTORE_PASSWORD={password}\n"
					"ANDROID_KEY_ALIAS=retriever\n"
					f"ANDROID_KEY_PASSWORD={password}\n")
		except OSError:
			KEYSTORE.unlink()
			raise
	print("Созданы packaging/retriever.p12 и packaging/android.env. Для обновлений нужна резервная копия обоих файлов.")


if __name__ == "__main__":
	main()
