const SVG_NS = 'http://www.w3.org/2000/svg';

export function $(id) {
  return document.getElementById(id);
}

export function el(tag, attrs, children) {
  const node = document.createElement(tag);
  if (attrs) {
    for (const [key, value] of Object.entries(attrs)) {
      if (value == null || value === false) continue;
      if (key === 'class') node.className = value;
      else if (key === 'text') node.textContent = value;
      else if (key === 'style') Object.assign(node.style, value);
      else if (key === 'on') {
        for (const [evt, handler] of Object.entries(value)) node.addEventListener(evt, handler);
      } else if (value === true) node.setAttribute(key, '');
      else node.setAttribute(key, String(value));
    }
  }
  if (children != null) {
    for (const child of [].concat(children).flat(2)) {
      if (child == null || child === false || child === '') continue;
      node.append(child.nodeType ? child : document.createTextNode(String(child)));
    }
  }
  return node;
}

function svgEl(tag, attrs) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  return node;
}

function strokeIcon(size, shapes) {
  const svg = svgEl('svg', {
    viewBox: '0 0 24 24', width: size, height: size, fill: 'none',
    stroke: 'currentColor', 'stroke-width': 1.8,
    'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': 'true'
  });
  for (const [tag, attrs] of shapes) svg.append(svgEl(tag, attrs));
  return svg;
}

function fillIcon(size, shapes, extra) {
  const attrs = {
    viewBox: '0 0 24 24', width: size, height: size,
    fill: 'currentColor', 'aria-hidden': 'true'
  };
  for (const [key, value] of Object.entries(extra || {})) attrs[key] = value;
  const svg = svgEl('svg', attrs);
  for (const [tag, shapeAttrs] of shapes) svg.append(svgEl(tag, shapeAttrs));
  return svg;
}

export function chevronIcon(size) {
  return strokeIcon(size || 12, [['path', { d: 'M9.5 5.5 16 12l-6.5 6.5' }]]);
}

export function playIcon() {
  return fillIcon(15, [['path', { d: 'M9 5.6 19 12 9 18.4z' }]], {
    stroke: 'currentColor', 'stroke-width': 1.2, 'stroke-linejoin': 'round'
  });
}

export function copyIcon() {
  return strokeIcon(13, [
    ['rect', { x: 9, y: 9, width: 11, height: 11, rx: 2.5 }],
    ['path', { d: 'M15 6.2V5.4A2.4 2.4 0 0 0 12.6 3H5.4A2.4 2.4 0 0 0 3 5.4v7.2A2.4 2.4 0 0 0 5.4 15h.8' }]
  ]);
}
