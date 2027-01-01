'use strict';

const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const {test} = require('node:test');
const {runInNewContext} = require('node:vm');

const filename = join(__dirname, '../src/telegram_web/bridge.html');
const html = readFileSync(filename, 'utf8');
// Сохраняем позиции исходного кода для отчёта покрытия V8.
const script = html.replace(/^<.*>$/gm, tag => ' '.repeat(tag.length)).replace('__BOOTSTRAP__', 'testBootstrap');
const nonce = 'A'.repeat(43);
const token = 'B'.repeat(42) + 'I';
const hello = [16, 0, 0, 0, 0, 0, 0, 1, 1];
const welcome = [17, 0, 0, 0, 0, 0, 0, 0];
const open = [1, 0, 0, 1, 0, 0, 0, 0];
const frame = [2, 0, 0, 1, 0, 0, 0, 1, 42];
const tick = () => new Promise(resolve => setImmediate(resolve));

function webview(hash = '#android=' + nonce) {
	const requests = [], messages = [], delays = [];
	const bridge = {
		postMessage(value) {
			messages.push(typeof value === 'string' ? JSON.parse(value) : Array.from(new Uint8Array(value)));
		},
	};
	const window = {TelegramWebProxy: bridge};
	window.top = window;
	const location = {protocol: 'https:', hash};
	runInNewContext(script, {
		window, location, performance, AbortController, DataView, Uint8Array,
		history: {replaceState: (_, __, path) => location.path = path},
		addEventListener: (event, f) => window[event] = f,
		setTimeout(fn, ms) {
			if (ms <= 2000) {
				delays.push(ms);
				return setImmediate(fn);
			}
		},
		clearTimeout: clearImmediate,
		fetch: (path, opts) => new Promise((resolve, reject) => {
			opts.signal?.addEventListener('abort', () => reject(new Error('abort')), {once: true});
			requests.push({
				path, ...opts, bytes: Array.from(new Uint8Array(opts.body)),
				async lost() {
					reject(new Error('connection lost'));
					await tick();
					await tick();
				},
				async answer(status, headers, body = []) {
					resolve(new Response(status === 204 ? null : Uint8Array.from(body), {status, headers}));
					await tick();
				},
			});
		}),
	}, {filename});
	return {
		messages, requests, delays, window, location,
		send: bytes => bridge.onmessage({data: typeof bytes === 'string' ? bytes : Uint8Array.from(bytes).buffer}),
	};
}

async function connected(mode = 'https') {
	const web = webview();
	assert.deepEqual(web.messages, [{t: 'tproxy-android-init', v: 1, nonce}]);
	assert.equal(web.location.path, '/');
	web.send(hello);
	const create = web.requests[0];
	assert.equal(create.path, '/api/v1/session');
	assert.equal(create.headers.Authorization, 'Bearer testBootstrap');
	assert.equal(create.headers['X-Lane-ID'], undefined);
	assert.deepEqual(create.bytes, hello);
	await create.answer(200, {
		'X-Session-Token': token, 'X-Carrier-Mode': mode, 'X-Down-Cursor': '0',
	}, welcome);
	assert.deepEqual(web.messages.slice(-2), [welcome, {t: 'status', state: 'connected'}]);
	return web;
}

test('WebView принимает только канонический nonce и HELLO', () => {
	for (const hash of ['', '#android=bad', '#android=' + nonce + 'A', '#android=' + nonce.slice(1) + 'B']) {
		assert.deepEqual(webview(hash).messages, []);
	}
	for (const invalid of [open, hello.slice(0, 7)]) {
		const web = webview();
		web.send(invalid);
		assert.deepEqual(web.requests, []);
		assert.deepEqual(web.messages.at(-1), {t: 'status', state: 'failed'});
	}
});

test('HTTPS повторяет запрос без смены номера, объединяет и разделяет кадры', async () => {
	const {requests, messages, send, delays} = await connected();
	const down = requests[1];
	assert.equal(down.path, '/api/v1/down');
	assert.equal(down.headers['X-Down-Cursor'], '0');
	send(open);
	send(frame);
	send(frame);
	assert.equal(requests.length, 3);
	const up = requests[2];
	assert.equal(up.path, '/api/v1/up');
	assert.equal(up.headers['X-Up-Seq'], '1');
	assert.deepEqual(up.bytes, open);
	await up.answer(503, {'Retry-After': '1'});
	await tick();
	assert.deepEqual(delays, [1000]);
	assert.deepEqual(requests[3].bytes, open);
	assert.deepEqual(requests[3].headers, up.headers);
	await requests[3].answer(204, {'X-Up-Ack': '1'});
	assert.deepEqual(requests[4].bytes, [...frame, ...frame]);
	assert.equal(requests[4].headers['X-Up-Seq'], '2');
	await requests[4].answer(204, {'X-Up-Ack': '2'});
	await down.answer(204, {'X-Down-Cursor': '0'});
	assert.equal(requests[5].headers['X-Down-Cursor'], '0');
	await requests[5].answer(200, {'X-Down-Cursor': '1'}, [...frame, ...frame]);
	assert.deepEqual(messages.slice(-2), [frame, frame]);
	assert.equal(requests[6].headers['X-Down-Cursor'], '1');
	send('{"t":"close"}');
	assert(requests[6].signal.aborted);
	assert.equal(requests[7].method, 'DELETE');
	assert.equal(requests[7].path, '/api/v1/session');
	for (const request of requests.slice(1)) {
		assert.equal(request.headers.Authorization, 'Bearer ' + token);
		assert.equal(request.headers['X-Lane-ID'], undefined);
		assert.equal(request.mode, 'same-origin');
		assert.equal(request.credentials, 'omit');
		assert.equal(request.redirect, 'error');
		assert.equal(request.referrerPolicy, 'no-referrer');
	}
});

function lane(requests, id, path) {
	return requests.filter(req => req.path === '/api/v1/' + path && req.headers['X-Lane-ID'] === String(id));
}

const openB = [1, 0xab, 0xcd, 0xef, 0, 0, 0, 0];
const frameB = [2, 0xab, 0xcd, 0xef, 0, 0, 0, 1, 7];
const close = [3, 0, 0, 1, 0, 0, 0, 0];

test('HTTPS-lanes независимо повторяет потерянные запросы и подтверждает потоки', async () => {
	const {requests, send, messages, delays} = await connected('https-lanes');
	const control = lane(requests, 0, 'down')[0];
	assert.equal(control.headers['X-Down-Cursor'], '0');
	send(open);
	send(frame);
	send(openB);
	send(frameB);
	const first = lane(requests, 1, 'up')[0];
	const second = lane(requests, 0xabcdef, 'up')[0];
	assert.equal(first.headers['X-Up-Seq'], '1');
	assert.equal(second.headers['X-Up-Seq'], '1');
	assert.equal(requests.length, 4);
	await first.answer(503, {'Retry-After': '1'});
	await tick();
	const retry = lane(requests, 1, 'up')[1];
	assert.deepEqual(retry.headers, first.headers);
	assert.deepEqual(retry.bytes, open);
	assert.equal(lane(requests, 1, 'down').length, 0);

	// Второй поток продвигается, пока первый ждёт подтверждения OPEN.
	await second.answer(204, {'X-Up-Ack': '1'});
	const upload = lane(requests, 0xabcdef, 'up')[1];
	assert.equal(upload.headers['X-Up-Seq'], '2');
	assert.deepEqual(upload.bytes, frameB);
	const poll = lane(requests, 0xabcdef, 'down')[0];
	assert.equal(poll.headers['X-Down-Cursor'], '0');
	await poll.lost();
	const replay = lane(requests, 0xabcdef, 'down')[1];
	assert.deepEqual(replay.headers, poll.headers);
	assert.deepEqual(delays, [1000, 250]);
	await replay.answer(200, {'X-Down-Cursor': '1'}, [...frameB, ...frameB]);
	assert.deepEqual(messages.slice(-2), [frameB, frameB]);
	assert.equal(lane(requests, 0xabcdef, 'down')[2].headers['X-Down-Cursor'], '1');

	await retry.answer(204, {'X-Up-Ack': '1'});
	const down = lane(requests, 1, 'down')[0];
	assert.equal(down.headers['X-Down-Cursor'], '0');
	assert.deepEqual(lane(requests, 1, 'up')[2].bytes, frame);
	await down.answer(200, {'X-Down-Cursor': '1'}, frame);
	assert.deepEqual(messages.at(-1), frame);
	send([6, 0, 0, 0, 0, 0, 0, 1, 42]);
	assert.equal(lane(requests, 0, 'up')[0].headers['X-Up-Seq'], '1');
	send('{"t":"close"}');
	assert(control.signal.aborted && upload.signal.aborted);
	assert(lane(requests, 1, 'down')[1].signal.aborted);
	assert(lane(requests, 0xabcdef, 'down')[2].signal.aborted);
	assert.equal(requests.at(-1).method, 'DELETE');
	assert.equal(requests.at(-1).headers['X-Lane-ID'], undefined);
});

test('Оба направления CLOSE освобождают очередь, запоздалый кадр не создаёт линию заново', async () => {
	for (const local of [false, true]) {
		const {requests, send, messages} = await connected('https-lanes');
		send(open);
		if (local) {
			send(frame);
			send(close);
		}
		await lane(requests, 1, 'up')[0].answer(204, {'X-Up-Ack': '1'});
		if (!local) {
			send(frame);
			send(frame);
		}
		const pending = lane(requests, 1, 'up')[1];
		assert.deepEqual(pending.bytes, local ? close : frame);
		const down = lane(requests, 1, 'down')[0];
		await down.answer(200, {'X-Down-Cursor': '1'}, local ? frame : close);
		assert.equal(messages.filter(Array.isArray).length, local ? 1 : 2);
		if (!local) assert.deepEqual(messages.at(-1), close);
		await lane(requests, 1, 'down')[1].answer(204, {'X-Down-Cursor': '1', 'X-Lane-Closed': '1'});
		assert(pending.signal.aborted);
		send(frame);
		send([4, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 1]);
		send(close);
		send(openB);
		await tick();
		assert.equal(lane(requests, 1, 'down').length, 2);
		assert.equal(lane(requests, 1, 'up').length, 2);
		assert.deepEqual(lane(requests, 0xabcdef, 'up')[0].bytes, openB);
		assert(!requests.some(r => r.method === 'DELETE'));
	}
});

test('HTTPS-lanes отклоняет весь смешанный пакет до передачи первого кадра', async () => {
	const {requests, send, messages} = await connected('https-lanes');
	send(open);
	await lane(requests, 1, 'up')[0].answer(204, {'X-Up-Ack': '1'});
	await lane(requests, 1, 'down')[0].answer(200, {'X-Down-Cursor': '1'}, [...frame, ...frameB]);
	assert.deepEqual(messages.filter(Array.isArray), [welcome]);
	assert.deepEqual(messages.at(-1), {t: 'status', state: 'failed'});
	assert.equal(requests.at(-1).method, 'DELETE');
});

test('Общий лимит очереди включает неподтверждённые пакеты разных линий', async () => {
	const {requests, send, messages} = await connected('https-lanes');
	send(open);
	send(openB);
	for (let i = 0; i < 8191; i++) {
		send(frame);
		send(frameB);
	}
	assert.equal(requests.length, 4);
	send(frame);
	assert.deepEqual(messages.at(-1), {t: 'status', state: 'failed'});
	assert.equal(requests.at(-1).method, 'DELETE');
});

test('Быстрый CLOSE сбрасывает ещё не отправленные DATA и не расходует общий бюджет', async () => {
	const {requests, send, messages} = await connected('https-lanes');
	const block = new Uint8Array(1024 * 1024 + 8);
	block.set([2, 0, 0, 1, 0, 16, 0, 0]);
	for (let id = 1; id <= 11; id++) {
		send([1, 0, 0, id, 0, 0, 0, 0]);
		block[3] = id;
		for (let n = 0; n < 3; n++) send(block);
		send([3, 0, 0, id, 0, 0, 0, 0]);
	}
	assert.equal(requests.length, 13);
	await lane(requests, 1, 'up')[0].answer(204, {'X-Up-Ack': '1'});
	assert.deepEqual(lane(requests, 1, 'up')[1].bytes, close);
	assert.deepEqual(messages.at(-1), {t: 'status', state: 'connected'});
});

test('Закрытие WebView отменяет и незавершённые опросы, и повторы после 503', async () => {
	const {requests, send, messages, window} = await connected('https-lanes');
	send(open);
	send(openB);
	await lane(requests, 1, 'up')[0].answer(204, {'X-Up-Ack': '1'});
	await lane(requests, 0xabcdef, 'up')[0].answer(503, {'Retry-After': '1'});
	window.pagehide();
	await tick();
	assert.equal(lane(requests, 0xabcdef, 'up').length, 1);
	assert(lane(requests, 1, 'down')[0].signal.aborted);
	assert.equal(requests.at(-1).method, 'DELETE');
	assert(!messages.some(m => m.state === 'failed'));
});

test('Оборванный пакет и неверное подтверждение завершают сеанс', async () => {
	for (const fault of ['truncated', 'ack', 'cursor']) {
		const {messages, requests, send, window} = await connected();
		if (fault === 'ack') {
			send(open);
			await requests[2].answer(204, {'X-Up-Ack': '2'});
		} else {
			const body = fault === 'truncated' ? [...frame, 1] : frame;
			await requests[1].answer(200, {'X-Down-Cursor': fault === 'cursor' ? '0' : '1'}, body);
		}
		assert.deepEqual(messages.slice(-2), [{t: 'status', state: 'connected'}, {t: 'status', state: 'failed'}]);
		window.pagehide();
		assert.equal(requests.filter(r => r.method === 'DELETE').length, 1);
	}
});
