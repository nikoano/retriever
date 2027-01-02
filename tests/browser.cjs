'use strict';

const assert = require('node:assert/strict');
const {execFileSync, spawn} = require('node:child_process');
const {once} = require('node:events');
const {mkdtempSync, rmSync, writeFileSync} = require('node:fs');
const {networkInterfaces, tmpdir} = require('node:os');
const {join, resolve} = require('node:path');
const {setTimeout: delay} = require('node:timers/promises');
const {chromium} = require('playwright-core');

const languages = {en: 'Overview', ru: 'Обзор', 'zh-CN': '运行概览'};
const cases = {
	aggregates: [[25, 50], 1.25],
	timber: [[4000, 100, 50], 0.02],
	ceramics: [[20, 20], 25],
	'native-plants': [[3, 40], 19],
	'architectural-photo': [[3000, 300], 25.4],
};
const listeners = Object.keys(cases).map((name, i) => ({
	name, listen: '127.0.0.1:' + (24890 + i), type: 'https', site: {theme: name},
	tls: {mode: 'manual', cert: 'cert.pem', key: 'key.pem'},
	auth: {username: 'reader', password: 'fixture'},
}));
const dashboard = {listen: '127.0.0.1:24889', refreshInterval: '1s'};
const hub = {
	listen: '127.0.0.1:24950',
	clients: ['workstation', 'waiting', 'mobile-with-a-long-instance-name'].map((name, i) => ({name, token: 'test-fixture-unique-token-' + i})),
};
const origin = 'http://' + dashboard.listen;

async function calculators(page) {
	for (const {name, listen} of listeners) {
		const [values, result] = cases[name];
		await page.goto('https://' + listen + '/en/tool/');
		for (const lang of Object.keys(languages)) {
			if (lang !== 'en') {
				await page.click('a[hreflang="' + lang + '"]');
				// Язык виден уже в HTML, а первое значение вычисляет отложенный tool.js.
				await page.waitForLoadState();
			}
			assert.equal(await page.getAttribute('html', 'lang'), lang);
			const initial = await page.textContent('output');
			assert.notEqual(initial, '—');
			const fields = page.locator('form input');
			for (const [i, value] of values.entries()) await fields.nth(i).fill(String(value));
			assert.equal(await page.textContent('output'), new Intl.NumberFormat(lang).format(result), name);
			await fields.first().fill('');
			assert.equal(await page.textContent('output'), '—');
			await page.click('button[type=reset]');
			await page.waitForFunction(value => document.querySelector('output').value === value, initial);
		}
	}
}

async function stats(page) {
	await page.goto(origin + '/stats');
	await page.waitForSelector('#legend time');
	assert(await page.isHidden('#update'));
	const versionRoute = '**/stats.json?range=*';
	await page.route(versionRoute, async route => {
		const response = await route.fetch();
		await route.fulfill({response, json: {...await response.json(), availableUpdate: '2.0.0'}});
	});
	await page.click('#refresh');
	await page.waitForSelector('#update');
	assert.equal(await page.textContent('#nextVersion'), 'v2.0.0');
	assert.equal(await page.locator('#listeners tbody tr').count(), listeners.length);
	assert.equal(await page.locator('#upstreams tbody tr').count(), 1);
	for (const width of [1366, 390]) {
		await page.setViewportSize({width, height: 844});
		for (const [lang, heading] of Object.entries(languages)) {
			await page.selectOption('#locale', lang);
			assert.equal(await page.getAttribute('html', 'lang'), lang);
			assert.equal(await page.textContent('h1'), heading);
			assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
		}
		const labels = new Set();
		for (const key of ['active', 'cpuPercent', 'rssBytes', 'traffic']) {
			const mode = page.locator('#modes [data-key="' + key + '"]');
			await mode.click();
			assert.equal(await mode.getAttribute('aria-pressed'), 'true');
			const label = await page.getAttribute('#graph', 'aria-label');
			labels.add(label);
			if (key === 'cpuPercent' || key === 'rssBytes') {
				const title = await mode.textContent();
				assert.equal(label, title);
				assert((await page.textContent('#legend')).includes(title));
			}
			assert.equal(await page.locator('#legend span').count(), key === 'traffic' ? 2 : 1);
			assert(await page.locator('#graph').evaluate(canvas =>
				canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data.some(Boolean)));
		}
		assert.equal(labels.size, 4);
	}
	await page.unroute(versionRoute);
	await page.click('#refresh');
	await page.waitForSelector('#update', {state:'hidden'});
	for (const [range, seconds] of [['1m',60], ['1h', 3600], ['24h', 86400], ['5m', 300]]) {
		const button = '#ranges [data-key="' + range + '"]';
		const [response] = await Promise.all([
			page.waitForResponse(origin + '/stats.json?range=' + range),
			page.click(button),
		]);
		assert.equal((await response.json()).history.rangeSecs, seconds);
		await page.waitForSelector(button + '[aria-pressed=true]');
	}
	const daily = '**/stats.json?range=24h';
	await page.route(daily, route => route.fulfill({status: 503}));
	await page.click('#ranges [data-key="24h"]');
	await page.waitForSelector('.live.failed');
	assert.equal(await page.getAttribute('#ranges [aria-pressed=true]', 'data-key'), '5m');
	assert.equal(await page.getAttribute('#json', 'href'), '/stats.json?range=5m');
	await page.unroute(daily);
	await page.click('#refresh');
	await page.waitForSelector('#ranges [data-key="24h"][aria-pressed=true]');
	assert.equal(await page.getAttribute('#json', 'href'), '/stats.json?range=24h');
	await page.waitForSelector('#certs tbody td');
	assert.equal(await page.locator('#certs tbody tr').count(), listeners.length);
	assert.equal(await page.locator('#certs tbody td').nth(1).textContent(), 'PEM');
	await page.route('**/stats.json*', async route => {
		const response = await route.fetch();
		const data = await response.json();
		delete data.instances;
		const session = {id: 42, ageSecs: 91, channels: 3, rx: 100, tx: 200, rttUs: 3000, openUs: 4000};
		const ssh = {connections: 1, maxConnections: 8, channels: 3, handshakes: 2, queued: 4, disconnects: 5, failures: 6, rttUs: 3000, openUs: 4000, sessions: [session]};
		data.upstreams.push({...data.upstreams[0], kind: 'ssh', name: 'test-ssh', ssh});
		data.dns = {requests: 131, proxied: 21, errors: 9};
		data.cache = {files: 12, bytes: 120, pending: 3, hits: 333, misses: 5};
		data.udp = {active: 1, packetsIn: 123, packetsOut: 111, rx: 100, tx: 90};
		await route.fulfill({response, json: data});
	});
	await page.click('#ranges [data-key="1m"]');
	await page.waitForSelector('#sessions tbody td');
	assert(!await page.isVisible('#fleet'));
	for (const lang of Object.keys(languages)) {
		await page.selectOption('#locale', lang);
		assert.deepEqual((await page.locator('#ssh tbody td').allTextContents()).slice(0,5), ['test-ssh', '1 / 8', '2', '3', '4']);
		assert.deepEqual((await page.locator('#sessions tbody td').allTextContents()).slice(0,2), ['test-ssh', '42']);
		for (const value of ['131','123 / 111','333']) assert((await page.textContent('#extra')).includes(value));
		assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
	}
	await page.unroute('**/stats.json*');
	await page.click('#theme');
	await page.reload();
	await page.waitForSelector('#content');
	assert.equal(await page.getAttribute('html', 'data-theme'), 'dark');
	assert.equal(await page.getAttribute('html', 'lang'), 'zh-CN');
}

async function fleet(page) {
	const json = async query => {
		const response = await fetch(origin + '/stats.json' + query);
		assert.equal(response.status, 200);
		assert.match(response.headers.get('cache-control'), /no-store/);
		const body = await response.text();
		assert(!body.includes('test-fixture-unique-token-') && !body.includes('bootId'));
		return JSON.parse(body);
	};
	for (const [query, status] of [['?instance=unknown', 404], ['?instance=waiting&instance=waiting', 400], ['?instance=waiting&range=invalid', 400]]) {
		assert.equal((await fetch(origin + '/stats.json' + query)).status, status);
	}
	const local = await json('');
	assert.deepEqual(local.instances.map(i => i.name), hub.clients.map(c => c.name));
	const fresh = await json('?instance=waiting&range=1h');
	assert.equal(fresh.current, null);
	assert(!('listeners' in fresh) && !('totals' in fresh));
	const report = {
		bootId: '00112233-4455-4677-8899-aabbccddeeff', sequence: 1, intervalSecs: 60,
		version: '0.14.0', os: 'windows', arch: 'x86_64', uptimeSecs: 450, temporary: true, partial: true,
		idle: false, passive: false, stopped: false, certificates: [],
		current: {...local.current, atMs: 1, active: 47, rxPerSec: 2048},
		metrics: {
			totals: {...local.totals, active: 47, total: 99},
			listeners: [{...local.listeners[0], name: 'agent-port'}],
			upstreams: local.upstreams, dns: local.dns, cache: null, udp: local.udp,
		},
	};
	async function publish() {
		const response = await fetch('http://' + hub.listen + '/v1/report', {
			method: 'POST', headers: {'Content-Type': 'application/json', Authorization: 'Bearer ' + hub.clients[0].token},
			body: JSON.stringify(report),
		});
		assert.equal(response.status, 204);
	}
	async function select(name) {
		await page.click('#fleet summary');
		await page.click('#instances button[data-instance="' + name + '"]');
	}
	await publish();
	await select('workstation');
	await page.waitForSelector('#instanceInfo .online');
	await page.waitForSelector('#legend time');
	assert.equal(await page.textContent('#instanceName'), 'workstation');
	assert.match(await page.textContent('#instanceInfo'), /Windows .*x86_64/);
	assert.equal(await page.textContent('#active'), '47');
	assert.equal(await page.locator('#listeners tbody tr').count(), 1);
	assert.equal(await page.locator('#listeners tbody td').first().textContent(), 'agent-port');
	assert(await page.isVisible('#trial'));
	assert(!await page.isVisible('#certs'));
	const [response] = await Promise.all([
		page.waitForResponse(origin + '/stats.json?range=24h&instance=workstation'),
		page.click('#ranges [data-key="24h"]'),
	]);
	const data = await response.json();
	assert.equal(data.partial, true);
	assert.equal(data.history.rangeSecs, 86400);
	assert.equal(data.history.samples.length, 1);
	assert(data.current.atMs > 1);
	await page.waitForSelector('#json[href="/stats.json?range=24h&instance=workstation"]');
	for (const width of [1366, 390]) {
		await page.setViewportSize({width, height: 844});
		for (const [lang, heading] of Object.entries(languages)) {
			await page.selectOption('#locale', lang);
			assert.equal(await page.textContent('h1'), heading);
			assert(await page.isVisible('#message.warning'));
			if (lang === 'ru') assert.equal(await page.textContent('#trial'), 'Работает временная конфигурация');
			const partial = {en: 'Partial report', ru: 'Неполный отчёт', 'zh-CN': '报告不完整'};
			assert((await page.textContent('#message')).includes(partial[lang]));
			await page.click('#fleet summary');
			assert.equal(await page.locator('#instances button').count(), 4);
			assert.equal(await page.getAttribute('#instances [aria-pressed=true]', 'data-instance'), 'workstation');
			assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
			await page.click('#fleet summary');
		}
	}
	report.sequence++;
	report.stopped = true;
	report.partial = false;
	await publish();
	await page.click('#refresh');
	await page.waitForSelector('#instanceInfo .offline');
	assert(await page.isVisible('#message.warning'));
	assert.equal(await page.textContent('#active'), '47');
	report.bootId = 'ffeeddcc-bbaa-4988-9766-554433221100';
	report.sequence = 1;
	report.stopped = report.temporary = false;
	report.idle = true;
	report.metrics.totals.active = report.current.active = 0;
	await publish();
	await page.waitForSelector('#instanceInfo .idle');
	assert(!await page.isVisible('#message') && !await page.isVisible('#trial'));
	assert.equal(await page.textContent('#active'), '0');
	await page.route('**/stats.json?*instance=workstation', route => route.fulfill({status: 404}));
	await page.click('#refresh');
	await page.waitForSelector('#instanceInfo .unavailable');
	assert(!await page.isVisible('#content'));
	assert(!await page.locator('#instances [data-instance="workstation"]').count());
	await select('waiting');
	await page.waitForFunction(() => document.getElementById('message').textContent.includes('首份报告'));
	assert(!await page.isVisible('#content'));
	assert(!await page.textContent('#uptime'));
	await select('');
	await page.waitForSelector('#content');
	assert.equal(await page.locator('#listeners tbody tr').count(), listeners.length);
}

async function check(dir) {
	execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
		'-nodes', '-days', '1', '-subj', '/CN=localhost', '-addext', 'subjectAltName=IP:127.0.0.1',
		'-keyout', 'key.pem', '-out', 'cert.pem'], {cwd: dir});
	writeFileSync(join(dir, 'config.json'), JSON.stringify({
		management: {hub}, dashboard, listeners, upstreams: [{type: 'direct'}], shutdownTimeout: '1s',
	}));
	const child = spawn(resolve(process.argv[2]), ['run', '-c', 'config.json'], {
		cwd: dir, env: {TOKIO_WORKER_THREADS: '2'}, stdio: 'inherit',
	});
	await once(child, 'spawn');
	const done = once(child, 'close');
	let browser;
	try {
		browser = await chromium.launch({executablePath: process.env.CHROMIUM || undefined});
		const page = await browser.newPage({ignoreHTTPSErrors: true, colorScheme: 'light'});
		page.setDefaultTimeout(8000);
		const errors = [];
		page.on('pageerror', e => errors.push(e.message));
		for (let i = 0; ; i++) {
			assert(child.exitCode === null && i < 100, 'Retriever не запустился');
			const response = await fetch(origin + '/stats.json', {signal: AbortSignal.timeout(3000)}).catch(() => null);
			if (response?.ok && (await response.json()).listeners.length === listeners.length) break;
			await delay(50);
		}
		await calculators(page);
		await stats(page);
		await fleet(page);
		assert.deepEqual(errors, []);
	} finally {
		child.kill();
		await browser?.close();
		await done;
	}
	assert.equal(child.exitCode, 0, 'Ошибка завершения Retriever');
}

assert(process.argv[2], 'Нужен путь к бинарнику Retriever');
assert.deepEqual(Object.keys(networkInterfaces()), ['lo'], 'Нужна изолированная сеть с loopback');
const dir = mkdtempSync(join(tmpdir(), 'retriever-browser-'));
check(dir).finally(() => rmSync(dir, {recursive: true})).catch(error => {
	console.error(error);
	process.exitCode = 1;
});
