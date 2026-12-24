#!/usr/bin/env python3
"""Сборка Windows Installer из корня репозитория в Linux."""

import re
import subprocess
import sys
import tempfile
import tomllib
import uuid
from pathlib import Path
from xml.etree import ElementTree


def dialogs(ui):
	windows, controls, events, conditions, boxes, styles = [], [], [], [], [], []
	for style in ui.findall("{*}TextStyle"):
		styles.append((style.get("Id"), style.get("FaceName"), style.get("Size"), "",
			1 if style.get("Bold") == "yes" else ""))
	for window in ui.findall("{*}Dialog"):
		name = window.get("Id")
		items = window.findall("{*}Control")
		tabs = [c.get("Id") for c in items if c.get("Type") in ("PushButton", "CheckBox")]
		default, = (c.get("Id") for c in items if c.get("Default") == "yes")
		cancel, = (c.get("Id") for c in items if c.get("Cancel") == "yes")
		windows.append((name, 50, 50, window.get("Width"), window.get("Height"), 7,
			window.get("Title"), tabs[0], default, cancel))
		for item in items:
			key, kind = item.get("Id"), item.get("Type")
			target = tabs[(tabs.index(key) + 1) % len(tabs)] if key in tabs else ""
			controls.append((name, key, kind, item.get("X"), item.get("Y"), item.get("Width"),
				item.get("Height"), 1 if kind == "Line" else 3, item.get("Property", ""),
				item.get("Text", ""), target, ""))
			if kind == "CheckBox":
				boxes.append((item.get("Property"), item.get("CheckBoxValue")))
			for condition in item.findall("{*}Condition"):
				conditions.append((name, key, condition.get("Action").capitalize(), condition.text))
			for order, action in enumerate(item.findall("{*}Publish"), 1):
				event = action.get("Event") or f"[{action.attrib['Property']}]"
				events.append((name, key, event, action.get("Value"), action.text, order))

	return [
		("Dialog", "Dialog HCentering VCentering Width Height Attributes Title Control_First Control_Default Control_Cancel",
			"s72 i2 i2 i2 i2 I4 L128 s50 S50 S50", "Dialog", windows),
		("Control", "Dialog_ Control Type X Y Width Height Attributes Property Text Control_Next Help",
			"s72 s50 s20 i2 i2 i2 i2 I4 S50 L0 S50 L50", "Dialog_ Control", controls),
		("ControlEvent", "Dialog_ Control_ Event Argument Condition Ordering",
			"s72 s50 s50 L255 S255 I2", "Dialog_ Control_ Event Argument Condition", events),
		("ControlCondition", "Dialog_ Control_ Action Condition", "s72 s50 s50 s255",
			"Dialog_ Control_ Action Condition", conditions),
		("CheckBox", "Property Value", "s72 L64", "Property", boxes),
		("TextStyle", "TextStyle FaceName Size Color StyleBits", "s72 s32 i2 I4 I2", "TextStyle", styles),
	]


def build(exe, out, work):
	version = tomllib.loads(Path("desktop/Cargo.toml").read_text())["package"]["version"]
	if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
		raise SystemExit("Ожидается версия X.Y.Z")
	code = uuid.uuid5(uuid.NAMESPACE_URL, f"https://github.com/nikoano/retriever/desktop/windows/{version}")
	msi = out / version / "retriever-desktop-windows-amd64.msi"
	msi.parent.mkdir(parents=True, exist_ok=True)

	ElementTree.register_namespace("", "http://schemas.microsoft.com/wix/2006/wi")
	tree = ElementTree.parse("desktop/packaging/windows.wxs")
	product = tree.find("{*}Product")
	ui = product.find("{*}UI")
	launch = product.find("{*}CustomAction")
	upgrade = product.find("{*}MajorUpgrade")
	# wixl не поддерживает UI и игнорирует порядок обновления и каталог RemoveFolder.
	for node in (ui, launch, product.find("{*}UIRef")):
		product.remove(node)
	if upgrade.attrib.pop("Schedule") != "afterInstallInitialize":
		raise SystemExit("Изменился порядок обновления в windows.wxs")
	folder = product.find(".//{*}RemoveFolder[@Directory]")
	directory = folder.attrib.pop("Directory")
	icon = product.find("{*}Icon")
	(work / "retriever.ico").symlink_to(Path(icon.get("SourceFile")).resolve(strict=True))
	icon.set("SourceFile", "retriever.ico")
	(work / "retriever.exe").symlink_to(exe)
	tree.write(work / "windows.wxs", encoding="utf-8")
	subprocess.run(["wixl", "-a", "x64", "-D", f"Version={version}", "-D", f"ProductCode={code}",
		"-D", "Exe=retriever.exe", "-o", msi, "windows.wxs"], cwd=work, check=True)

	# Без явной смены кодировки wixl теряет сообщения на русском языке.
	page = work / "codepage.idt"
	page.write_bytes(f"\r\n\r\n{product.get('Codepage')}\t_ForceCodepage\r\n".encode())
	messages = [("NOT WIX_DOWNGRADE_DETECTED", upgrade.get("DowngradeErrorMessage"))]
	messages.extend((c.text, c.get("Message")) for c in product.findall("{*}Condition"))
	tables = dialogs(ui)
	tables.append(("LaunchCondition", "Condition Description", "s255 l255", "Condition", messages))
	args = ["msibuild", msi, "-i", page]
	for name, columns, types, keys, rows in tables:
		path = work / f"{name}.idt"
		lines = [columns.split(), types.split(), [name, *keys.split()], *rows]
		path.write_text("".join("\t".join(map(str, row)) + "\r\n" for row in lines), encoding="utf-8")
		args.extend(["-i", path])

	font = ui.find("{*}Property[@Id='DefaultUIFont']").get("Value")
	args.extend([
		"-q", f"INSERT INTO Property (Property, Value) VALUES ('DefaultUIFont', '{font}')",
		"-q", f"INSERT INTO CustomAction (Action, Type, Source) VALUES ('{launch.get('Id')}', 210, '{launch.get('FileKey')}')",
		# wixl считает PE-файл неверсионированным, хотя у него есть VERSIONINFO.
		"-q", f"UPDATE File SET Version = '{version}.0' WHERE File = 'ClientExe'",
		"-q", "DELETE FROM MsiFileHash WHERE File_ = 'ClientExe'",
		"-q", f"UPDATE RemoveFile SET DirProperty = '{directory}' WHERE FileKey = '{folder.get('Id')}'",
		"-q", "UPDATE InstallExecuteSequence SET Sequence = 1501 WHERE Action = 'RemoveExistingProducts'",
	])
	for table in ("InstallUISequence", "AdminUISequence"):
		for show in ui.findall(f"{{*}}{table}/{{*}}Show"):
			order = -1 if show.get("OnExit") == "success" else int(show.attrib["Sequence"])
			args.extend(["-q", f"INSERT INTO {table} (Action, Condition, Sequence) VALUES ('{show.get('Dialog')}', '{show.text or ''}', {order})"])
	subprocess.run(args, check=True)


if __name__ == "__main__":
	with tempfile.TemporaryDirectory() as tmp:
		build(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(), Path(tmp))
