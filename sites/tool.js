const form = document.querySelector('form');
const fields = Array.from(form.querySelectorAll('input'));
const output = form.querySelector('output');
const format = new Intl.NumberFormat(document.documentElement.lang, {maximumSignificantDigits: 7});
const topic = document.body.className;
const calculate = {
	'aggregates': (area, depth) => area * depth / 1000,
	'timber': (length, width, thickness) => length * width * thickness / 1e9,
	'ceramics': (diameter, shrinkage) => diameter / (1 - shrinkage / 100),
	'native-plants': (area, spacing) => Math.ceil((area * 10000) / (spacing * spacing)),
	'architectural-photo': (width, density) => width / density * 2.54
};

if (topic === 'ceramics') {
	fields[1].min = '0';
	fields[1].max = '99.99';
}

function update() {
	const valid = fields.every(field => field.validity.valid);
	output.value = valid ? format.format(calculate[topic](...fields.map(field => field.valueAsNumber))) : '—';
}

form.addEventListener('input', update);
form.addEventListener('reset', () => requestAnimationFrame(update));
form.addEventListener('submit', event => event.preventDefault());
update();
