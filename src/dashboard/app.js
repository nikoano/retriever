'use strict';

const text={
	title:['Overview','Обзор','运行概览'],
	instance:['Instance','Экземпляр','实例'],
	agents:['Agents','Агенты','代理端'],
	hub:['Local Hub','Локальный Hub','本地 Hub'],
	online:['Online','В сети','在线'],
	never:['No reports','Нет отчётов','暂无报告'],
	stale:['Overdue','Задержка','已逾期'],
	offline:['Offline','Не в сети','离线'],
	lastSeen:['Last report','Последний отчёт','上次报告'],
	waiting:['Waiting for this agent’s first report.','Ожидание первого отчёта агента.','正在等待该代理端的首份报告。'],
	partial:['Partial report. The agent reached its detail limit.','Неполный отчёт. Агент достиг лимита детализации.','报告不完整。代理端已达到详细数据上限。'],
	previous:['Showing the last report. Readings may be out of date.','Показан последний отчёт. Данные могут быть устаревшими.','正在显示上次报告，数据可能已过时。'],
	missing:['Agent unavailable. Choose a different instance.','Агент недоступен. Выберите другой экземпляр.','代理端不可用，请选择其他实例。'],
	update:['Retriever update available','Доступно обновление Retriever','Retriever 有新版本'],
	readonly:['Read only','Только чтение','只读'],
	theme:['Switch theme','Сменить тему','切换主题'],
	trial:['Temporary configuration in use','Работает временная конфигурация','当前使用临时配置'],
	uptime:['Uptime','Время работы','运行时间'],
	loading:['Connecting…','Подключение…','正在连接…'],
	failed:['No connection','Нет связи','连接失败'],
	updated:['Updated','Обновлено','更新时间'],
	refresh:['Refresh','Обновить','刷新'],
	traffic:['Traffic','Трафик','流量'],
	connections:['Connections','Подключения','连接'],
	active:['Active','Активные','活跃连接'],
	total:['Total','Всего','总计'],
	errors:['Errors','Ошибки','错误'],
	ratio:['of connections','подключений','占连接总数'],
	rx:['Received','Получено','接收'],
	tx:['Sent','Отправлено','发送'],
	resources:['Process','Процесс','进程'],
	one:['1m','1 мин','1 分钟'],
	five:['5m','5 мин','5 分钟'],
	hour:['1h','1 ч','1 小时'],
	day:['24h','24 ч','24 小时'],
	listeners:['Listeners','Входы','入站'],
	upstreams:['Upstreams','Выходы','出站'],
	ssh:['SSH pools','Пулы SSH','SSH 连接池'],
	sessions:['SSH sessions','Сессии SSH','SSH 会话'],
	certs:['TLS certificates','Сертификаты TLS','TLS 证书'],
	cache:['Mirror cache','Кеш зеркала','镜像缓存'],
	off:['Disabled','Выключен','已关闭'],
	days:['d','д.','天'],
	second:['s','с','秒'],
	ms:['ms','мс','毫秒'],
	hours:['h','ч','小时'],
	minutes:['m','мин','分钟'],
	name:['Name','Имя','名称'],
	source:['Source','Источник','来源'],
	until:['Expires (UTC)','До (UTC)','到期日期 (UTC)'],
	daysLeft:['Days left','Осталось дней','剩余天数'],
	kind:['Protocol','Протокол','协议'],
	addr:['Address','Адрес','地址'],
	via:['Route','Маршрут','路由'],
	state:['Status','Состояние','状态'],
	age:['Age','Время','时长'],
	attempts:['Attempts','Попытки','尝试次数'],
	queued:['Queued','Очередь','排队'],
	opening:['Handshakes','Установка','握手中'],
	established:['Sessions','Сессии','会话'],
	channels:['Channels','Каналы','通道'],
	lost:['Disconnects','Обрывы','断开次数'],
	failures:['Failures','Сбои','失败次数'],
	delay:['Channel open','Открытие канала','通道建立'],
	req:['Queries','Запросы','查询'],
	local:['Proxied','Через прокси','代理解析'],
	size:['Storage','Занято','已用空间'],
	objects:['Files','Файлы','文件'],
	writing:['Writes','Записывается','写入中'],
	hits:['Hits','Попадания','命中'],
	misses:['Misses','Промахи','未命中'],
	udp:['Associations','Ассоциации','关联'],
	datagrams:['Datagrams ↓ / ↑','Датаграммы ↓ / ↑','数据报 ↓ / ↑'],
	ok:['Online','Работает','在线'],
	idle:['Idle','Простой','空闲'],
	error:['Error','Ошибка','错误'],
	backoff:['Retry delay','Пауза','退避中'],
	expired:['Expired','Истёк','已过期'],
	unavailable:['Unavailable','Недоступен','不可用'],
	empty:['Nothing configured','Нет настроенных служб','暂无配置'],
	sampling:['Collecting samples…','Сбор данных…','正在采样…'],
};

const locales=['en','ru','zh-CN'];
const el=id=>document.getElementById(id);
const tr=k=>text[k]?.[locale]??k;
const node=(tag,value,cls)=>{
	const n=document.createElement(tag);
	if(value!=null)n.textContent=value;
	if(cls)n.className=cls;
	return n;
};
function get(key){
	try{return localStorage.getItem('retriever.'+key)}catch{return null}
}
function save(key,value){
	try{localStorage.setItem('retriever.'+key,value)}catch{}
}

let locale=locales.indexOf(get('language'));
if(locale<0)locale=['en','ru','zh'].indexOf(navigator.language.split('-')[0]);
if(locale<0)locale=0;
let dark=(get('theme')??(matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light'))==='dark';
let stats,failed=false,updatedAt,mode='traffic',range='5m',shownRange=range,timer,pending;
let number,decimal,clock,shortTime,relative;
let instance='',agents,hub,missing=false;

function localize(){
	const lang=locales[locale];
	document.documentElement.lang=lang;
	document.title='Retriever · '+tr('title');
	el('locale').value=lang;
	document.querySelectorAll('[data-i]').forEach(n=>n.textContent=tr(n.dataset.i));
	document.querySelectorAll('[data-title]').forEach(n=>{
		n.title=tr(n.dataset.title);
		n.setAttribute('aria-label',n.title);
	});
	const options={hour:'2-digit',minute:'2-digit',hour12:false};
	number=new Intl.NumberFormat(lang,{maximumFractionDigits:0});
	decimal=new Intl.NumberFormat(lang,{maximumFractionDigits:1});
	relative=new Intl.RelativeTimeFormat(lang,{numeric:'auto'});
	shortTime=new Intl.DateTimeFormat(lang,options);
	clock=new Intl.DateTimeFormat(lang,{...options,second:'2-digit'});
	render();
}

function duration(seconds){
	const parts=[86400,3600,60,1].map((n,i)=>{
		const value=Math.floor(seconds/n);
		seconds%=n;
		return value?value+' '+tr(['days','hours','minutes','second'][i]):'';
	});
	return parts.filter(Boolean).slice(0,2).join(' ')||'0 '+tr('second');
}
function bytes(n,rate=false){
	if(n==null)return '—';
	const units=locale===1?['Б','КиБ','МиБ','ГиБ','ТиБ','ПиБ','ЭиБ']:['B','KiB','MiB','GiB','TiB','PiB','EiB'];
	let d=0;
	while(n>=1024&&d<units.length-1){d++;n/=1024;}
	return decimal.format(n)+' '+units[d]+(rate?'/'+tr('second'):'');
}
const ms=n=>n?decimal.format(n/1000)+' '+tr('ms'):'—';
const pct=n=>n==null?'—':(n>0&&n<0.1?'<'+decimal.format(0.1):decimal.format(n))+' %';
const num=n=>number.format(n);
const stat=(key,value)=>{
	const at=value.lastIndexOf(' ');
	el(key).replaceChildren(at>0?value.slice(0,at):value,node('span',at>0?value.slice(at):''));
};

function table(id,columns,rows,empty=true){
	const host=el(id);
	host.hidden=!empty&&!rows.length;
	if(host.hidden){host.replaceChildren();return;}
	const title=node('h2',tr(id));
	title.append(node('span',num(rows.length)));
	const oldScroll=host.querySelector('.clip')?.scrollLeft||0;
	const clip=node('div',null,'panel clip');
	const table=node('table');
	table.setAttribute('aria-label',tr(id));
	const head=table.createTHead().insertRow();
	const body=table.createTBody();
	const labels=columns.map(([key,cls])=>{
		const label=tr(key);
		const th=node('th',label,cls);
		th.scope='col';
		head.append(th);
		return label;
	});
	for(const values of rows){
		const row=body.insertRow();
		values.forEach((v,i)=>{
			const cell=row.insertCell();
			cell.dataset.label=labels[i];
			cell.className=columns[i][1]||'';
			if(v instanceof Node)cell.append(v);
			else cell.textContent=v;
		});
	}
	clip.append(rows.length?table:node('div',tr('empty'),'empty'));
	host.replaceChildren(title,clip);
	clip.scrollLeft=oldScroll;
}
const statusTag=s=>node('span',tr(s),'status '+s);
const kind=k=>node('span',k,'kind');
const errorCount=n=>node('span',num(n),n?'errorValue':'');
function detail(title,lines){
	const block=node('section',null,'panel detail');
	const list=node('dl');
	for(const [k,v] of lines){
		const line=node('div');
		line.append(node('dt',tr(k)),node('dd',v));
		list.append(line);
	}
	block.append(node('h3',title),list);
	return block;
}

function lastReport(seconds){
	if(seconds==null)return '';
	const [unit,amount]=seconds>=86400?['day',86400]:seconds>=3600?['hour',3600]:seconds>=60?['minute',60]:['second',1];
	return tr('lastSeen')+' '+relative.format(-Math.floor(seconds/amount),unit);
}

function platform(item){
	const names={linux:'Linux',windows:'Windows',macos:'macOS',android:'Android',ios:'iOS'};
	const os=Object.hasOwn(names,item.os)?names[item.os]:item.os;
	return [os,item.arch,item.version&&'v'+item.version].filter(Boolean).join(' · ');
}

function renderFleet(){
	el('fleet').hidden=!agents;
	if(!agents)return;
	const active=instance?agents.find(a=>a.name===instance):hub;
	el('instanceName').textContent=instance||tr('hub');
	el('agentCount').textContent=num(agents.length);
	const info=el('instanceInfo');
	info.replaceChildren();
	if(active&&!missing){
		info.append(statusTag(instance?active.state:'online'));
		const system=platform(stats?.current?stats:active);
		if(system)info.append(node('span',system));
		if(instance&&active.lastSeenSecs!=null)info.append(node('span',lastReport(active.lastSeenSecs)));
	}else info.append(statusTag('unavailable'));

	const list=el('instances');
	// Не заменяем сами кнопки при опросе, чтобы не терять фокус клавиатуры.
	const items=[hub,...agents];
	while(list.childElementCount>items.length)list.lastElementChild.remove();
	items.forEach((item,index)=>{
		let button=list.children[index];
		if(!button){
			button=node('button');
			list.append(button);
		}
		button.dataset.instance=item.name;
		button.setAttribute('aria-pressed',item.name===instance);
		button.replaceChildren(
			node('strong',item.name||tr('hub')),statusTag(item.state),
			node('small',platform(item)),node('small',lastReport(item.lastSeenSecs))
		);
	});
}

function url(period){
	return '/stats.json?range='+period+(instance?'&instance='+encodeURIComponent(instance):'');
}

function render(){
	el('fresh').parentNode.classList.toggle('failed',failed);
	el('fresh').textContent=failed?tr('failed')+(updatedAt?' · '+clock.format(updatedAt):''):updatedAt?(instance?'Hub':tr('updated'))+' '+clock.format(updatedAt):tr('loading');
	el('json').href=url(stats?shownRange:range);
	renderFleet();
	el('content').hidden=!stats?.current;
	el('trial').hidden=!stats?.temporary;
	el('update').hidden=!hub?.availableUpdate||!!instance;
	el('nextVersion').textContent=hub?.availableUpdate?'v'+hub.availableUpdate:'';
	el('version').textContent=el('smallVersion').textContent=hub?.version?'v'+hub.version:'';
	el('uptime').textContent=stats?.current?tr('uptime')+' · '+duration(stats.uptimeSecs):'';
	const stale=instance&&agents?.some(a=>a.name===instance&&['stale','offline'].includes(a.state));
	const message=el('message');
	const notes=[];
	if(instance){
		if(missing)notes.push(tr('missing'));
		else if(!stats)notes.push(tr(failed?'failed':'loading'));
		else if(!stats.current)notes.push(tr('waiting'));
		else{
			if(stale)notes.push(tr('previous'));
			if(stats.partial)notes.push(tr('partial'));
		}
	}
	message.hidden=!notes.length;
	message.classList.toggle('warning',Boolean(notes.length&&stats?.current));
	message.textContent=notes.join(' ');
	if(!stats?.current)return;
	const {totals:t,current:p,listeners,upstreams,cache,dns,udp,certificates}=stats;
	el('active').textContent=num(t.active);
	el('total').textContent=tr('total')+' '+num(t.total);
	stat('rx',bytes(p.rxPerSec,true));
	stat('tx',bytes(p.txPerSec,true));
	el('rxTotal').textContent=tr('total')+' '+bytes(t.rx);
	el('txTotal').textContent=tr('total')+' '+bytes(t.tx);
	el('errors').textContent=num(t.errors);
	el('ratio').textContent=t.total&&t.total>=t.errors?pct(t.errors*100/t.total)+' '+tr('ratio'):'—';
	stat('process',pct(p.cpuPercent)+' CPU');
	el('memory').textContent=bytes(p.rssBytes)+' RSS';

	const peers=[['name','txt'],['kind','txt']];
	const traffic=[['errors'],['rx'],['tx']];
	const counters=t=>[num(t.active),num(t.total),errorCount(t.errors),bytes(t.rx),bytes(t.tx)];
	table('listeners',[...peers,['addr','txt mono'],['via','txt via'],['active'],['total'],...traffic],
		listeners.map(l=>[l.name,kind(l.kind),l.listen,l.via.join(' → ')||'—',...counters(l.traffic)]));
	table('upstreams',[...peers,['state','txt'],['active'],['attempts'],...traffic],
		upstreams.map(u=>[u.name,kind(u.kind),statusTag(u.status),...counters(u.traffic)]));
	const pools=upstreams.filter(u=>u.ssh);
	table('ssh',[['name','txt'],['established'],['opening'],['channels'],['queued'],['RTT'],['delay'],['lost'],['failures']],
		pools.map(({name,ssh:s})=>[name,num(s.connections)+' / '+num(s.maxConnections),num(s.handshakes),num(s.channels),num(s.queued),ms(s.rttUs),ms(s.openUs),num(s.disconnects),errorCount(s.failures)]),false);
	table('sessions',[['name','txt'],['ID'],['age'],['channels'],['rx'],['tx'],['RTT'],['delay']],
		pools.flatMap(({name,ssh})=>ssh.sessions.map(s=>[name,num(s.id),duration(s.ageSecs),num(s.channels),bytes(s.rx),bytes(s.tx),ms(s.rttUs),ms(s.openUs)])),false);
	table('certs',[['name','txt'],['source','txt'],['until'],['daysLeft']],
		certificates.map(c=>[c.listener,c.source,c.expires||'—',c.daysLeft==null?statusTag('unavailable'):c.daysLeft<0?statusTag('expired'):node('span',num(c.daysLeft),c.daysLeft<7?'errorValue':'')]),false);
	el('extra').replaceChildren(
		detail('SmartDNS',[['req',num(dns.requests)],['local',num(dns.proxied)],['SERVFAIL',num(dns.errors)]]),
		detail('SOCKS5 · UDP',[['udp',num(udp.active)],['datagrams',num(udp.packetsIn)+' / '+num(udp.packetsOut)],['rx',bytes(udp.rx)],['tx',bytes(udp.tx)]]),
		detail(tr('cache'),cache?[['objects',num(cache.files)],['size',bytes(cache.bytes)],['writing',num(cache.pending)],['hits',num(cache.hits)],['misses',num(cache.misses)]]:[['state',tr('off')]])
	);
	el('history').hidden=!stats.historySecs;
	for(const b of el('ranges').children){
		const max={'1m':60,'5m':300,'1h':3600,'24h':86400}[b.dataset.key];
		b.hidden=stats.historySecs<=({'1m':0,'5m':60,'1h':300,'24h':3600})[b.dataset.key];
		b.textContent=stats.historySecs>=max?tr(b.dataset.i):duration(stats.historySecs);
	}
	draw();
}

function draw(hover){
	if(!stats?.current||!stats.historySecs)return;
	for(const b of el('modes').children)b.setAttribute('aria-pressed',b.dataset.key===mode);
	for(const b of el('ranges').children)b.setAttribute('aria-pressed',b.dataset.key===shownRange);
	const graph=el('graph');
	const label=el('modes').querySelector('[aria-pressed=true]').textContent;
	graph.setAttribute('aria-label',label);
	const w=graph.clientWidth,h=graph.clientHeight,dpr=Math.min(devicePixelRatio||1,3);
	graph.width=w*dpr;graph.height=h*dpr;
	const c=graph.getContext('2d');
	c.scale(dpr,dpr);
	const props=getComputedStyle(document.documentElement);
	const color=k=>props.getPropertyValue('--'+k).trim();
	const {samples:points,rangeSecs,stepSecs}=stats.history;
	const series=mode==='traffic'?['rxPerSec','txPerSec']:[mode];
	const lines=series.map(k=>[k,k==='txPerSec'?'tx':'rx']);
	const format=mode==='traffic'?n=>bytes(n,true):mode==='rssBytes'?bytes:mode==='cpuPercent'?pct:num;
	const left=8,right=w-78,bottom=h-27,top=14;
	const end=stats.current.atMs;
	const earliest=points[0]?.atMs??end;
	const start=Math.max(end-rangeSecs*1000,Math.min(end-30000,earliest));
	const x=p=>left+(p.atMs-start)*(right-left)/(end-start);
	let peak=1;
	for(const p of points)for(const k of series)peak=Math.max(peak,p[k]||0);
	const multiple=Math.pow(10,Math.floor(Math.log10(peak)));
	const max=mode==='active'?Math.ceil(peak/4)*4:Math.ceil(peak/multiple)*multiple;
	const y=n=>bottom-n/max*(bottom-top);
	c.font='11px system-ui, sans-serif';
	c.textBaseline='middle';
	c.fillStyle=color('muted');
	c.strokeStyle=color('border');
	for(let i=0;i<5;i++){
		const value=max*i/4,py=Math.round(y(value))+.5;
		c.beginPath();c.moveTo(left,py);c.lineTo(right,py);c.stroke();
		c.fillText(format(value),right+10,py,64);
	}
	const count=w<420?2:w<800?4:6;
	for(let i=0;i<=count;i++){
		c.textAlign=i===0?'left':i===count?'right':'center';
		c.fillText((end-start<60000*count?clock:shortTime).format(start+(end-start)*i/count),left+(right-left)*i/count,h-9);
	}
	const legend=el('legend');
	legend.replaceChildren();
	if(!points.length){legend.textContent=tr('sampling');return;}
	let selected=points.at(-1),delta=Infinity;
	if(hover!=null){
		for(const p of points){
			const distance=Math.abs(x(p)-hover);
			if(distance<delta){selected=p;delta=distance;}
		}
		c.strokeStyle=color('muted');c.beginPath();c.moveTo(x(selected),top);c.lineTo(x(selected),bottom);c.stroke();
	}
	legend.append(node('time',clock.format(selected.atMs)));
	for(const [key,tone] of lines){
		const tint=color(tone);
		let group=[];
		function segment(){
			if(!group.length)return;
			if(group.length===1){
				const p=group[0];
				c.beginPath();c.arc(x(p),y(p[key]),2.5,0,Math.PI*2);c.fillStyle=tint;c.fill();
				group=[];
				return;
			}
			c.beginPath();c.moveTo(x(group[0]),y(group[0][key]));
			for(const p of group)c.lineTo(x(p),y(p[key]));
			c.lineWidth=2;c.strokeStyle=tint;c.stroke();
			const fill=c.createLinearGradient(0,top,0,bottom);
			fill.addColorStop(0,tint+'41');fill.addColorStop(1,tint+'03');
			c.lineTo(x(group.at(-1)),bottom);c.lineTo(x(group[0]),bottom);c.closePath();
			c.fillStyle=fill;c.fill();
			group=[];
		}
		for(const p of points){
			if(p[key]==null||group.length&&p.atMs-group.at(-1).atMs>stepSecs*2500)segment();
			if(p[key]!=null)group.push(p);
		}
		segment();
		if(selected[key]!=null){
			c.fillStyle=tint;c.beginPath();c.arc(x(selected),y(selected[key]),3,0,Math.PI*2);c.fill();
		}
		const title=mode==='traffic'?tr(tone):label;
		legend.append(node('span',title+' '+(selected[key]==null?'—':format(selected[key])),mode==='traffic'?tone:''));
	}
}

async function reload(){
	clearTimeout(timer);
	pending?.abort();
	const token=pending=new AbortController();
	const limit=setTimeout(()=>token.abort(),15000);
	el('refresh').disabled=true;
	try{
		const response=await fetch(url(range),{cache:'no-store',signal:token.signal});
		if(pending!==token)return;
		if(!response.ok){
			if(instance&&response.status===404){
				stats=null;missing=true;
				agents=agents.filter(a=>a.name!==instance);
			}
			throw Error();
		}
		const data=await response.json();
		if(pending!==token)return;
		if((data.instance||'')!==instance||instance&&!data.instances?.some(a=>a.name===instance))throw Error();
		if(!instance)hub={name:'',state:'online',os:data.os,arch:data.arch,version:data.version,availableUpdate:data.availableUpdate};
		agents=data.instances;
		stats=data;
		missing=false;failed=false;updatedAt=Date.now();
		if(range==='24h'&&stats.historySecs<=3600)range=stats.historySecs<=300?'5m':'1h';
		if(range==='1h'&&stats.historySecs<=300)range='5m';
		if(range==='5m'&&stats.historySecs<=60)range='1m';
		shownRange=range;
		render();
	}catch{
		if(pending===token){failed=true;render();}
	}finally{
		clearTimeout(limit);
		if(pending===token){
			el('refresh').disabled=false;
			timer=setTimeout(reload,stats?.refreshMs||5000);
		}
	}
}

function applyTheme(){
	document.documentElement.dataset.theme=dark?'dark':'light';
	draw();
}
el('theme').onclick=()=>{dark=!dark;save('theme',dark?'dark':'light');applyTheme()};
el('locale').onchange=e=>{locale=locales.indexOf(e.target.value);save('language',e.target.value);localize()};
el('refresh').onclick=reload;
el('instances').onclick=e=>{
	const button=e.target.closest('button');
	if(!button)return;
	el('fleet').open=false;
	el('fleet').querySelector('summary').focus();
	if(button.dataset.instance===instance)return;
	instance=button.dataset.instance;
	stats=null;updatedAt=null;missing=false;failed=false;
	render();
	reload();
};
for(const b of el('modes').children)b.onclick=()=>{mode=b.dataset.key;draw()};
for(const b of el('ranges').children)b.onclick=()=>{range=b.dataset.key;reload()};
el('graph').onpointermove=e=>draw(e.offsetX);
el('graph').onpointerleave=()=>draw();
new ResizeObserver(()=>draw()).observe(el('graph'));
applyTheme();
localize();
reload();
