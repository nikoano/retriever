#!/usr/bin/env python3
"""Локальные ссылки, переводы, примеры и версии в документации. Сеть не нужна."""

import os
import re
import sys
import tomllib
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

from markdown_it import MarkdownIt


ROOT = Path(__file__).resolve().parents[1]
MD = MarkdownIt().enable("table")
LANGUAGES = ("English", "Русский", "简体中文")
TRILINGUAL = Path("vendor/beam-sys/PATCH.md")
CHANGELOG = Path("CHANGELOG.md")
README = tuple(map(Path, ("README.md", "README.ru.md", "README.zh-CN.md")))


def translations(path):
	if path in README:
		return README
	if path.parts[0] == "docs":
		name = path.relative_to("docs")
		if name.parts[0] in ("en", "zh-CN"):
			name = name.relative_to(name.parts[0])
		return tuple(Path("docs") / folder / name for folder in ("en", "", "zh-CN"))
	name = re.sub(r"\.(en|zh-CN)$", "", path.stem)
	return tuple(path.with_name(name + suffix) for suffix in (".en.md", ".md", ".zh-CN.md"))


CHANGELOGS = translations(CHANGELOG)


class Page(HTMLParser):
	def __init__(self, path):
		super().__init__()
		self.links = []
		self.anchors = set()
		self.switches = set()
		self.blocks = []
		self.releases = []
		self.guides = {}
		self.text = (ROOT / path).read_text(encoding="utf-8")
		tokens = MD.parse(self.text)
		for i, token in enumerate(tokens):
			self.line = token.map[0] + 1 if token.map else 1
			if token.type == "heading_open":
				title = tokens[i + 1]
				if token.tag == "h2" and path in CHANGELOGS:
					self.releases.append((title.content, 0))
					self.guides[title.content] = set()
				text = "".join(t.content for t in title.children if t.type in ("text", "code_inline"))
				slug = re.sub(r"[^\w -]", "", text.lower()).replace(" ", "-")
				anchor = slug
				n = 0
				while anchor in self.anchors:
					n += 1
					anchor = f"{slug}-{n}"
				self.anchors.add(anchor)
			elif token.type == "list_item_open" and token.level == 1 and self.releases:
				name, count = self.releases[-1]
				self.releases[-1] = (name, count + 1)
			elif token.type in ("fence", "code_block"):
				self.blocks.append((token.info, token.content))
			elif token.type == "html_block":
				self.feed(token.content)
			elif token.type == "inline":
				for j, child in enumerate(token.children):
					if child.type == "html_inline":
						self.feed(child.content)
					elif child.type == "image":
						self.links.append((self.line, child.attrGet("src")))
					elif child.type == "link_open":
						url = child.attrGet("href")
						self.links.append((self.line, url))
						if self.releases:
							link = urlsplit(url)
							if not link.scheme and not link.netloc and link.path.endswith(".md"):
								self.guides[self.releases[-1][0]].add(translations(Path(unquote(link.path)))[1])
						label = token.children[j + 1].content
						if label in LANGUAGES:
							self.switches.add((label, url))
		self.close()

	def handle_starttag(self, tag, attrs):
		for name, value in attrs:
			if name in ("src", "href") and value:
				self.links.append((self.line, value))
			if value and (name == "id" or (tag == "a" and name == "name")):
				self.anchors.add(value)


def documents():
	for base, dirs, names in os.walk(ROOT):
		if Path(base) == ROOT:
			dirs[:] = [d for d in dirs if d not in (".git", ".idea", "target", "cache", "acme", "smartdns")]
		if "node_modules" in dirs:
			dirs.remove("node_modules")
		for name in names:
			if name.endswith(".md"):
				yield (Path(base) / name).relative_to(ROOT)


def main():
	pages = {path: Page(path) for path in sorted(documents())}
	version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
	errors = []
	links = anchors = 0
	for path, page in pages.items():
		group = translations(path)
		for line, url in page.links:
			link = urlsplit(url)
			if link.scheme or link.netloc:
				continue
			links += 1
			target = (ROOT / path.parent / unquote(link.path)).resolve() if link.path else ROOT / path
			if not target.is_relative_to(ROOT) or not target.exists():
				errors.append(f"{path}:{line} — нет файла или каталога {url}")
				continue
			dest_path = target.relative_to(ROOT)
			if dest_path in pages and dest_path not in group and TRILINGUAL not in (path, dest_path):
				if translations(dest_path).index(dest_path) != group.index(path):
					errors.append(f"{path}:{line} — ссылка ведёт на другой язык {url}")
			if link.fragment:
				anchors += 1
				dest = pages.get(dest_path)
				if dest is None or unquote(link.fragment) not in dest.anchors:
					errors.append(f"{path}:{line} — нет якоря {url}")

		if path == TRILINGUAL:
			for language in LANGUAGES:
				if f"**{language}" not in page.text:
					errors.append(f"{path} — нет раздела {language}")
			continue
		for language, target in zip(LANGUAGES, group):
			if target not in pages:
				errors.append(f"{path} — нет перевода {target}")
				continue
			ref = Path(os.path.relpath(target, path.parent)).as_posix()
			if (language, ref) not in page.switches:
				errors.append(f"{path} — нет переключателя {language} на {ref}")
			if path == group[1] and page.blocks != pages[target].blocks:
				errors.append(f"{path} и {target} — примеры кода различаются")

	releases = pages[CHANGELOG].releases if CHANGELOG in pages else []
	for path in CHANGELOGS:
		local = pages[path].releases if path in pages else []
		if not local or local[0][0] != version:
			errors.append(f"{path} — ожидается первый раздел ## {version}")
		if [name for name, _ in local] != [name for name, _ in releases] or len(local) != len(dict(local)):
			errors.append(f"{path} — проверьте версии, их порядок и дубликаты в сравнении с CHANGELOG.md")
			continue
		for (name, expected), (_, actual) in zip(releases, local):
			if pages[path].guides[name] != pages[CHANGELOG].guides[name]:
				errors.append(f"{path} — в разделе {name} ссылки на инструкции отличаются от CHANGELOG.md")
			if not actual or actual != expected:
				errors.append(f"{path} — проверьте пункты раздела {name}, в CHANGELOG.md их {expected}")
	if errors:
		sys.exit("\n".join(errors))
	print(f"Документация проверена. Страниц {len(pages)}, локальных ссылок {links}, из них с якорями {anchors}.")


if __name__ == "__main__":
	main()
