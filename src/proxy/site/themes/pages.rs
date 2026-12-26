use super::{LANGS, Pages};
use serde::Deserialize;
use std::fmt::Write;

type Text = [String; 3];

#[derive(Deserialize)]
struct Book {
	brand: String,
	icon: String,
	title: Text,
	subject: Text,
	lead: Text,
	alt: Text,
	collection: Text,
	intro: Text,
	items: [Item; 4],
	journal: Text,
	articles: [Article; 2],
	tool: Tool,
}

#[derive(Deserialize)]
struct Item {
	slug: String,
	title: Text,
	tag: Text,
	lead: Text,
	notes: Text,
	trial: Text,
	art: String,
}

#[derive(Deserialize)]
struct Article {
	slug: String,
	title: Text,
	lead: Text,
	steps: [(Text, Text); 3],
}

#[derive(Deserialize)]
struct Tool {
	title: Text,
	lead: Text,
	inputs: Vec<(Text, f64)>,
	result: Text,
	example: Text,
}

const GUIDE: [&str; 3] = ["Guides", "Статьи", "文章"];
const TOOL: [&str; 3] = ["Calculator", "Расчёт", "计算器"];

pub(super) fn render(name: &str, data: &str) -> Pages {
	// Тексты и рисунки входят в сборку. Путь из запроса служит только ключом готовой страницы.
	let book: Book = serde_json::from_str(data).expect("embedded site");
	let mut pages = Pages::new();
	pages.insert(
		"/favicon.svg".to_owned(),
		format!(
			r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">{}</svg>"#,
			book.icon
		),
	);
	for (i, lang) in LANGS.iter().enumerate() {
		let mut page = |path: &str, title: &str, body: String| {
			let mut menu = String::new();
			for (section, link) in [
				("collection/", book.collection[i].as_str()),
				("journal/", GUIDE[i]),
				("tool/", TOOL[i]),
			] {
				let current = if path.starts_with(section) {
					r#" aria-current="location""#
				} else {
					""
				};
				write!(menu, r#"<a href="/{lang}/{section}"{current}>{link}</a>"#).unwrap();
			}
			let mut locales = String::new();
			for (code, label) in LANGS.iter().zip(["EN", "RU", "中文"]) {
				let current = if code == lang {
					r#" aria-current="page""#
				} else {
					""
				};
				write!(
					locales,
					r#"<a lang="{code}" hreflang="{code}" href="/{code}/{path}"{current}>{label}</a>"#
				)
				.unwrap();
			}
			let script = if path == "tool/" {
				r#"<script src="/tool.js" defer></script>"#
			} else {
				""
			};
			let brand = format!(
				r#"<a class="brand" href="/{lang}/"><img src="/favicon.svg" width="36" height="36" alt="">{}</a>"#,
				book.brand
			);
			let subject = &book.subject[i];
			pages.insert(
				format!("/{lang}/{path}"),
				format!(
					r#"<!doctype html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · {}</title>
<link rel="icon" href="/favicon.svg">
<link rel="stylesheet" href="/site.css">
{script}
</head>
<body class="{name}">
<header>{brand}<nav>{menu}</nav><div class="lang">{locales}</div></header>
<main>{body}</main>
<footer>{brand}<span>{subject}</span><div class="lang">{locales}</div></footer>
</body>
</html>"#,
					book.brand
				),
			);
		};

		let mut cards = String::new();
		for (n, item) in book.items.iter().enumerate() {
			let title = &item.title[i];
			let lead = &item.lead[i];
			let tag = &item.tag[i];
			let art = format!(
				r#"<div class="plate"><svg aria-hidden="true" viewBox="0 0 320 210">{}</svg><b>0{}</b></div>"#,
				item.art,
				n + 1
			);
			write!(cards,r#"<a class="card" href="/{lang}/collection/{}/">{art}<small>{tag}</small><h3>{title} <span>↗</span></h3><p>{lead}</p></a>"#,item.slug).unwrap();

			let next = &book.items[(n + 1) % book.items.len()];
			let next_link = format!(
				r#"<a class="more" href="/{lang}/collection/{}/">{} →</a>"#,
				next.slug, next.title[i]
			);
			let key = ["Try this", "Практика", "动手试试"][i];
			let notes = &item.notes[i];
			let trial = &item.trial[i];
			page(
				&format!("collection/{}/", item.slug),
				title,
				format!(
					r#"<article class="detail">
{art}<div><small>{tag}</small><h1>{title}</h1><p class="lead">{lead}</p><p>{notes}</p>
<h2>{key}</h2><p>{trial}</p>{next_link}</div></article>{}"#,
					book.banner(i)
				),
			);
		}
		let mut guides = String::new();
		for (n, article) in book.articles.iter().enumerate() {
			let title = &article.title[i];
			let lead = &article.lead[i];
			let number = n + 1;
			write!(guides,r#"<a class="row" href="/{lang}/journal/{}/"><small>0{number}</small><div><h3>{title}</h3><p>{lead}</p></div><span>↗</span></a>"#,article.slug).unwrap();
			let mut steps = String::new();
			for (j, (heading, copy)) in article.steps.iter().enumerate() {
				write!(
					steps,
					r#"<section><small>0{}</small><div><h2>{}</h2><p>{}</p></div></section>"#,
					j + 1,
					heading[i],
					copy[i]
				)
				.unwrap();
			}
			let next = &book.articles[1 - n];
			page(
				&format!("journal/{}/", article.slug),
				title,
				format!(
					r#"<article class="article">
<small><a href="/{lang}/journal/">{}</a> / 0{number}</small><h1>{title}</h1><p class="lead">{lead}</p>
{steps}<a class="more" href="/{lang}/journal/{}/">{} →</a></article>"#,
					GUIDE[i], next.slug, next.title[i]
				),
			);
		}
		let collection = &book.collection[i];
		let journal = &book.journal[i];
		let title = &book.title[i];
		let photo = format!(
			r#"<img class="cover" src="/cover.webp" alt="{}">"#,
			book.alt[i]
		);
		let banner = book.banner(i);
		page(
			"",
			title,
			format!(
				r#"<section class="hero"><div><small>{}</small><h1>{title}</h1><p class="lead">{}</p><a class="button" href="/{lang}/collection/">{collection} ↗</a></div>{photo}</section>
<div class="block"><h2>{collection}</h2><div class="grid">{cards}</div></div>{banner}
<div class="block"><h2>{journal}</h2>{guides}</div>"#,
				book.subject[i], book.lead[i]
			),
		);
		page(
			"collection/",
			collection,
			format!(
				r#"<section class="opening"><small>{}</small><h1>{collection}</h1><p class="lead">{}</p></section><div class="grid catalog">{cards}</div>{banner}"#,
				book.subject[i], book.intro[i]
			),
		);
		page(
			"journal/",
			journal,
			format!(
				r#"<section class="opening"><small>{}</small><h1>{journal}</h1></section>{guides}{photo}"#,
				book.subject[i]
			),
		);

		let tool = &book.tool;
		let mut inputs = String::new();
		for (label, value) in &tool.inputs {
			write!(inputs,r#"<label>{}<input type="number" step="any" min="0.0001" max="1000000" required value="{value}"></label>"#,label[i]).unwrap();
		}
		let hint = ["Example", "Пример", "示例"][i];
		page(
			"tool/",
			&tool.title[i],
			format!(
				r#"<section class="calculator"><div><small>{}</small><h1>{}</h1><p class="lead">{}</p><h2>{hint}</h2><p>{}</p></div>
<form>{inputs}<p>{}<output aria-live="polite">—</output></p><button class="button" type="reset">{}</button></form></section>"#,
				TOOL[i],
				tool.title[i],
				tool.lead[i],
				tool.example[i],
				tool.result[i],
				["Reset", "Сбросить", "重置"][i]
			),
		);
	}
	pages
}

impl Book {
	fn banner(&self, i: usize) -> String {
		format!(
			r#"<a class="banner" href="/{}/tool/"><small>{}</small><strong>{}</strong><span>→</span></a>"#,
			LANGS[i], TOOL[i], self.tool.title[i]
		)
	}
}
