'use strict';

// Запуск на Linux: node tests/telegram_web_load.cjs target/release/retriever
const assert = require('node:assert/strict');
const {execFileSync, spawn, spawnSync} = require('node:child_process');
const {createCipheriv, createHash, createHmac, randomBytes} = require('node:crypto');
const {once} = require('node:events');
const {mkdtempSync, readFileSync, rmSync, writeFileSync} = require('node:fs');
const http2 = require('node:http2');
const {createServer} = require('node:net');
const {networkInterfaces, tmpdir} = require('node:os');
const {join, resolve} = require('node:path');
const {setTimeout: delay} = require('node:timers/promises');
const {runInNewContext} = require('node:vm');

const domain = 'telegram.example.test';
const dc = '149.154.167.51';
const keys = Array.from({length: 10}, (_, i) => ({name: 'client-' + i, secret: 'dd' + randomBytes(16).toString('hex')}));
const ports = {https: 8443, 'https-lanes': 8444};
const sockets = new Set();
const windowSize = 4 << 20;
let failure;

function isolate() {
	assert.equal(process.platform, 'linux');
	assert(process.argv[2], 'Нужен путь к бинарнику Retriever');
	// Учитываются и интерфейсы без назначенных адресов. На хосте ничего не настраивается.
	const names = JSON.parse(execFileSync('ip', ['-j', 'link'])).map(item => item.ifname);
	if (names.length === 1 && names[0] === 'lo' && networkInterfaces().lo?.some(a => a.address === dc)) return;
	assert(!process.env.RETR_WEB_ISOLATED, 'Не удалось изолировать сеть');
	const args = process.getuid() === 0 ? [] : ['--map-root-user'];
	const result = spawnSync('unshare', ['--net', ...args, 'sh', '-ec',
		`ip link set lo up; ip addr add ${dc}/32 dev lo; exec "$@"`, 'load', process.execPath, ...process.argv.slice(1)],
		{stdio: 'inherit', env: {...process.env, RETR_WEB_ISOLATED: '1'}});
	if (result.error) throw result.error;
	process.exit(result.status ?? 1);
}

function configure(cwd) {
	for (const key of ['host', 'client']) {
		execFileSync('ssh-keygen', ['-q', '-t', 'ed25519', '-N', '', '-C', 'load', '-f', key], {cwd});
	}
	writeFileSync(join(cwd, 'known'), '[127.0.0.1]:2206 ' + readFileSync(join(cwd, 'host.pub')));
	execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
		'-nodes', '-days', '1', '-subj', '/CN=' + domain, '-addext', 'subjectAltName=DNS:' + domain,
		'-keyout', 'key.pem', '-out', 'cert.pem'], {cwd, stdio: 'pipe'});
	const listeners = Object.entries(ports).map(([carrier, port]) => ({
		type: 'telegramWeb', name: carrier, carrier, listen: '127.0.0.1:' + port, domain,
		keys, via: ['relay'], site: {theme: 'ceramics'},
		tls: {mode: 'manual', cert: 'cert.pem', key: 'key.pem'},
	}));
	writeFileSync(join(cwd, 'config.json'), JSON.stringify({
		listeners, metrics: {listen: '127.0.0.1:8888'}, shutdownTimeout: '1s',
		server: {listen: '127.0.0.1:2206', username: 'load', hostKey: 'host', authorizedKeys: 'client.pub'},
		upstreams: [{type: 'ssh', name: 'relay', host: '127.0.0.1', port: 2206, username: 'load',
			privateKey: 'client', knownHosts: 'known', pool: {maxQueue: 512}}],
	}));
	return readFileSync(join(cwd, 'cert.pem'));
}

function cipher(header, reverse, secret) {
	const bytes = reverse ? Buffer.from(header).reverse() : header;
	let key = bytes.subarray(8, 40);
	if (secret) key = createHash('sha256').update(key).update(secret).digest();
	return createCipheriv('aes-256-ctr', key, bytes.subarray(40, 56));
}

// Эхо за прямым транспортом ЦОДа. Каждый поток приходит сюда по своему каналу SSH.
function echo(socket) {
	sockets.add(socket);
	socket.on('close', () => sockets.delete(socket));
	socket.on('error', error => failure ??= error);
	socket.on('drain', () => { if (!socket.blocked) socket.resume(); });
	let rx, tx, pending = Buffer.alloc(0);
	socket.on('data', data => {
		if (!rx) {
			pending = Buffer.concat([pending, data]);
			if (pending.length < 64) return;
			const header = pending.subarray(0, 64);
			rx = cipher(header, false);
			tx = cipher(header, true);
			const clear = rx.update(header);
			if (clear.readUInt32LE(56) !== 0xdddddddd || clear.readInt16LE(60) !== 2) {
				failure = new Error('Неверный транспорт или номер ЦОДа');
				return socket.destroy();
			}
			data = pending.subarray(64);
			pending = null;
		}
		if (data.length) {
			const clear = rx.update(data);
			socket.marker ??= clear[0];
			if (!socket.write(tx.update(clear))) socket.pause();
		}
	});
}

async function until(test, reason, ms = 30000) {
	const deadline = performance.now() + ms;
	for (;;) {
		if (failure) throw failure;
		if (await test()) return;
		assert(performance.now() < deadline, reason);
		await delay(3);
	}
}

async function metrics(active, total) {
	const r = await fetch('http://127.0.0.1:8888/metrics', {signal: AbortSignal.timeout(3000)});
	assert.equal(r.status, 200);
	const text = await r.text();
	for (const [name, value] of Object.entries({
		'ssh_channels{upstream="relay"}': active,
		'ssh_queued{upstream="relay"}': 0,
		'upstream_dials_total{upstream="relay",transport="ssh",result="success"}': total,
		'upstream_dials_total{upstream="relay",transport="ssh",result="error"}': 0,
	})) assert(text.includes(`retriever_${name} ${value}\n`), `${name} != ${value}`);
}

async function request(h2, path, {method = 'GET', headers = {}, body, signal} = {}) {
	const req = h2.request({':method': method, ':path': path, ':authority': domain, ...headers},
		{signal: signal || AbortSignal.timeout(10000)});
	const head = once(req, 'response');
	req.end(body ? Buffer.from(body) : undefined);
	const [{':status': status, ...fields}] = await head;
	const chunks = [];
	for await (const chunk of req) chunks.push(chunk);
	return {
		status, headers: new Headers(Object.entries(fields)),
		arrayBuffer: async () => Uint8Array.from(Buffer.concat(chunks)).buffer,
	};
}

function frame(type, id, data = Buffer.alloc(0)) {
	const header = Buffer.alloc(8);
	header[0] = type;
	header.writeUIntBE(id, 1, 3);
	header.writeUInt32BE(data.length, 4);
	return Uint8Array.from(Buffer.concat([header, data])).buffer;
}

// Запускается именно сценарий, полученный с HTTPS-входа. Подменена только граница с WebView.
async function webview(h2, carrier, index = 0) {
	const dd = Buffer.from(keys[index % keys.length].secret, 'hex');
	const secret = dd.subarray(1);
	const bridge = createHmac('sha256', dd).update('tdesktop-web-proxy-bridge-v1\n' + domain).digest('base64url');
	const page = await request(h2, '/?bridge=' + bridge);
	assert.equal(page.status, 200);
	const html = Buffer.from(await page.arrayBuffer()).toString();
	const script = html.match(/<script [^>]+>([\s\S]+)<\/script>/)[1];
	const streams = [];
	let welcome = false, deleted = false, busy = 0;
	function receive(value) {
		if (typeof value === 'string') {
			assert.notEqual(JSON.parse(value).state, 'failed', 'Ошибка моста');
			return;
		}
		const b = Buffer.from(value), id = b.readUIntBE(1, 3);
		if (b[0] === 17) { welcome = true; return; }
		const stream = streams[id];
		if (b[0] === 4) {
			stream.credit += b.readUInt32BE(8);
			assert(stream.credit <= windowSize);
			stream.progress = performance.now();
			return;
		}
		assert.equal(b[0], 2, 'Поток закрыт до завершения передачи');
		const data = stream.rx.update(b.subarray(8));
		assert(data.equals(stream.data.subarray(stream.read, stream.read + data.length)), 'Нарушена целостность данных');
		stream.read += data.length;
		stream.receivedAt = performance.now();
		assert(stream.read <= stream.sent);
		const grant = Buffer.alloc(4);
		grant.writeUInt32BE(data.length);
		send(frame(4, id, grant));
	}
	const native = {postMessage(value) {
		try { receive(value); } catch (error) { failure ??= error; }
	}};
	const send = data => native.onmessage({data});
	const window = {TelegramWebProxy: native};
	window.top = window;
	const location = {protocol: 'https:', hash: '#android=' + randomBytes(32).toString('base64url')};
	runInNewContext(script, {
		window, location, performance, AbortController, DataView, Uint8Array, setTimeout, clearTimeout,
		history: {replaceState() {}}, addEventListener() {},
		async fetch(path, opts) {
			try {
				const r = await request(h2, path, opts);
				if (opts.signal?.aborted) return r;
				if (r.status === 503 && path.endsWith('/up') && opts.headers['X-Lane-ID'] === '1') busy++;
				else assert(r.status === 200 || r.status === 204, `${path}: ${r.status}`);
				if (opts.method === 'DELETE') deleted = true;
				else if (path.endsWith('/session')) assert.equal(r.headers.get('x-carrier-mode'), carrier);
				return r;
			} catch (error) {
				if (!opts.signal?.aborted) failure ??= error;
				throw error;
			}
		},
	});
	send(frame(16, 0, Buffer.of(1)));
	await until(() => welcome, 'Нет WELCOME');
	return {
		open(id, size) {
			const header = randomBytes(64);
			header.writeUInt32LE(0xdddddddd, 56);
			header.writeInt16LE(2, 60);
			const tx = cipher(header, false, secret);
			const stream = streams[id] = {
				rx: cipher(header, true, secret), data: randomBytes(size), sent: 0, read: 0,
				credit: windowSize - 64, progress: performance.now(),
				write(n) {
					assert(this.credit >= n && this.sent + n <= size);
					const payload = tx.update(this.data.subarray(this.sent, this.sent + n));
					this.sent += n;
					this.credit -= n;
					send(frame(2, id, payload));
				},
			};
			stream.data[0] = id;
			tx.update(header).copy(header, 56, 56);
			send(frame(1, id));
			send(frame(2, id, header));
			stream.write(1024);
			return stream;
		},
		get retries() { return busy; },
		async close() {
			send('{"t":"close"}');
			await until(() => deleted, 'Не подтверждено удаление сеанса');
		},
	};
}

async function burst(connections) {
	const clients = await Promise.all(connections.map((h2, i) => webview(h2, 'https-lanes', i)));
	const start = performance.now();
	const all = clients.flatMap(c => Array.from({length: 32}, (_, i) => c.open(i + 1, 1024)));
	await until(() => all.every(s => s.read === 1024), 'Не все 512 потоков получили ответ');
	const elapsed = Math.max(...all.map(s => s.receivedAt)) - start;
	assert.equal(sockets.size, 512);
	await metrics(512, 512);
	await Promise.all(clients.map(c => c.close()));
	await until(() => !sockets.size, 'Остались соединения с ЦОДом');
	await metrics(0, 512);
	return {keys: keys.length, streams: 512, burst_ms: Math.round(elapsed)};
}

async function reconnect(h2) {
	for (let i = 0; i < 160; i++) {
		const client = await webview(h2, 'https', i);
		await client.close();
	}
	return {cycles: 160};
}

async function lanes(h2) {
	const client = await webview(h2, 'https-lanes');
	const file = client.open(1, (24 << 20) + 1024);
	const chat = client.open(2, 2048);
	await until(() => file.read === 1024 && chat.read === 1024, 'Не прогреты оба канала');
	assert.equal(client.retries, 0);
	const slow = [...sockets].find(socket => socket.marker === 1);
	slow.blocked = true;
	slow.pause();
	function pump() {
		while (file.sent < file.data.length && file.credit >= 65536) file.write(65536);
	}
	// Ждём реального заполнения очереди или остановки движения окна первого канала.
	await until(() => {
		pump();
		return file.sent >= windowSize && (client.retries || (file.credit < 65536 && performance.now() - file.progress > 250));
	}, 'Не удалось создать обратное давление');
	assert.equal(file.read, 1024);
	assert(file.sent < file.data.length);
	const blocked = client.retries ? '503' : 'window';
	const start = performance.now();
	chat.write(1024);
	await until(() => chat.read === 2048, 'Короткое сообщение ждёт большой файл', 900);
	const latency = chat.receivedAt - start;
	assert(latency < 900);
	slow.blocked = false;
	slow.resume();
	await until(() => {
		pump();
		return file.read === file.data.length;
	}, 'Передача файла не возобновилась');
	await metrics(2, 514);
	await client.close();
	await until(() => !sockets.size, 'Каналы не закрыты');
	await metrics(0, 514);
	return {file_mib: 24, blocked, message_ms: +latency.toFixed(2), retries: client.retries};
}

async function check(cwd) {
	const ca = configure(cwd);
	const server = createServer(echo);
	const report = {};
	const child = spawn(resolve(process.argv[2]), ['run', '-c', 'config.json'], {
		cwd, env: {TOKIO_WORKER_THREADS: '2'}, stdio: ['inherit', 2, 2],
	});
	const done = once(child, 'close');
	try {
		await once(server.listen(443, dc), 'listening');
		await until(async () => {
			assert.equal(child.exitCode, null, 'Retriever завершился при запуске');
			try { await metrics(0, 0); return true; }
			catch (error) { if (error.cause?.code !== 'ECONNREFUSED') throw error; }
		}, 'Retriever не запущен', 10000);
		// В каждом WebView своё соединение HTTP/2. Долгие /down разных
		// клиентов не должны занимать слоты одного общего HTTP/2-соединения.
		const connections = [];
		async function connect(mode) {
			const h2 = http2.connect('https://127.0.0.1:' + ports[mode], {
				servername: domain, ca, settings: {initialWindowSize: 8 << 20},
			});
			connections.push(h2);
			h2.on('error', error => failure ??= error);
			await once(h2, 'connect');
			assert.equal(h2.alpnProtocol, 'h2');
			h2.setLocalWindowSize(16 << 20);
			return h2;
		}
		try {
			const users = await Promise.all(Array.from({length: 16}, () => connect('https-lanes')));
			report['https-lanes'] = {...await burst(users), ...await lanes(users[0])};
			report.https = await reconnect(await connect('https'));
		} finally {
			for (const h2 of connections) h2.destroy();
		}
		if (failure) throw failure;
	} finally {
		server.close();
		for (const s of sockets) s.destroy();
		child.kill();
		await done;
	}
	assert.equal(child.exitCode, 0);
	console.log(JSON.stringify(report));
}

isolate();
const root = mkdtempSync(join(tmpdir(), 'retriever-tg-load-'));
check(root).finally(() => rmSync(root, {recursive: true})).catch(error => {
	console.error(error);
	process.exit(1);
});
