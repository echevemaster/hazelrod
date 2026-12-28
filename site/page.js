// Results recorded from Hazelrod 0.1.0 with the 24 products and the definition
// in `examples`. The first three of each list, and the same products merged.
const searches = [
  {
    keyword: ["Auriculares con cable LX-100", "Auriculares inalámbricos LX-900", "Parlante bluetooth portátil"],
    meaning: ["Parlante bluetooth portátil", "Auriculares con cable LX-100", "Auriculares inalámbricos LX-900"],
    merged: ["Auriculares con cable LX-100", "Parlante bluetooth portátil", "Auriculares inalámbricos LX-900"],
    why: "“Sonarte headphones”. Sonarte is a brand that also makes speakers, and meaning puts the speaker first. The wired headphones are near the top of both lists, so they win.",
  },
  {
    keyword: [],
    meaning: ["Calefactor cerámico portátil", "Estufa eléctrica halógena", "Cafetera espresso automática"],
    merged: ["Calefactor cerámico portátil", "Estufa eléctrica halógena", "Cafetera espresso automática"],
    why: "“Something to heat the apartment”. No product has those words, so keywords find nothing. Meaning finds the two heaters, and then the closest thing left, a coffee machine.",
  },
  {
    keyword: ["Aire acondicionado split frío calor"],
    meaning: ["Heladera no frost 400 litros", "Protector solar factor 50", "Calefactor cerámico portátil"],
    merged: ["Aire acondicionado split frío calor", "Heladera no frost 400 litros", "Protector solar factor 50", "Calefactor cerámico portátil"],
    why: "“Not being hot in summer”. Here meaning gets it wrong and suggests a fridge. The word “calor” saves the search: the air conditioner comes first.",
  },
  {
    keyword: ["Auriculares inalámbricos LX-900", "Auriculares con cable LX-100"],
    meaning: ["Auriculares inalámbricos LX-900", "Auriculares con cable LX-100", "Notebook 15 pulgadas"],
    merged: ["Auriculares inalámbricos LX-900", "Auriculares con cable LX-100", "Notebook 15 pulgadas"],
    why: "A model code. Both ways agree on the exact product, so it stays first.",
  },
];

// Without this script the page has a link to the commands instead.
const link = document.querySelector("a.copy");
const main = Object.assign(document.createElement("button"), { type: "button", className: link.className, textContent: "Copy install commands" });
link.replaceWith(main);
for (const node of document.querySelectorAll(".copy, .queries, #choose")) node.hidden = false;

const rod = document.getElementById("rod");
const svg = rod.querySelector(".twigs");
const lists = { keyword: ".keyword ol", meaning: ".meaning ol", merged: ".stem ol" };
const narrow = matchMedia("(max-width: 60rem)");
let current = 0;

const shape = (name, attributes) => {
  const node = document.createElementNS("http://www.w3.org/2000/svg", name);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
  return node;
};

// One twig: bark, a lit upper side, and the pale marks that hazel bark has.
const twig = (path, kind) => {
  const [bark, light, marks] = kind === "keyword"
    ? ["#6d4331", "#96644b", "#d6b59f"]
    : ["#55761c", "#86a63f", "#d5e39c"];
  return [
    shape("path", { class: "strand", d: path, stroke: bark, "stroke-width": 9 }),
    shape("path", { class: "strand", d: path, stroke: light, "stroke-width": 3, transform: "translate(0 -1.8)" }),
    shape("path", { class: "strand", d: path, stroke: marks, "stroke-width": 1.6, "stroke-dasharray": "5 41 3 67 6 29", transform: "translate(0 1.4)" }),
  ];
};

const catkin = (x, y, length, lean) => {
  const group = shape("g", { transform: `translate(${x} ${y}) rotate(${lean})` });
  group.append(shape("path", { d: "M0 -6V8", stroke: "#6d4331", "stroke-width": 2.5 }));
  const rows = Math.round(length / 7);
  for (let i = rows; i >= 0; i--) {
    const half = 7.5 * Math.min(1, .62 + i * .16, .5 + (rows - i) * .14);
    const top = 6 + i * 7;
    for (const side of [-1, 0, 1]) {
      group.append(shape("ellipse", {
        cx: side * half * .62, cy: top + (side ? 0 : 3), rx: half * .52, ry: 5.4,
        fill: side ? "#e3b71f" : "#f7dc5c", stroke: "#8f6a0c", "stroke-width": .8,
      }));
    }
  }
  return group;
};

const flower = (x, y) => {
  const group = shape("g", { transform: `translate(${x} ${y})` });
  for (const angle of [-62, -38, -14, 12, 36, 60]) {
    group.append(shape("path", { d: "M0 0Q2 -9 0 -17", fill: "none", stroke: "#b0103e", "stroke-width": 2.6, "stroke-linecap": "round", transform: `rotate(${angle})` }));
  }
  group.append(shape("ellipse", { cx: 0, cy: 2, rx: 6.5, ry: 7.5, fill: "#55761c" }));
  return group;
};

function draw() {
  const box = rod.getBoundingClientRect();
  const line = (node) => node.getBoundingClientRect().bottom - box.top;
  const search = searches[current];
  const ends = [...rod.querySelectorAll(lists.merged + " li")].map(line);
  const strands = [];
  for (const kind of ["keyword", "meaning"]) {
    rod.querySelectorAll(lists[kind] + " li:not(.none)").forEach((item, i) => {
      strands.push({ kind, from: line(item), to: search.merged.indexOf(search[kind][i]) });
    });
  }
  // Twigs that end in the same product arrive side by side.
  for (const strand of strands) {
    const pair = strands.filter((other) => other.to === strand.to);
    strand.end = ends[strand.to] + (pair.indexOf(strand) - (pair.length - 1) / 2) * 8;
  }
  svg.replaceChildren();
  const width = box.width;
  const lanes = [...strands].sort((a, b) => a.end - b.end);
  const gap = 7;
  const top = [];

  if (narrow.matches) {
    strands.forEach((strand, i) => {
      const x = width - 22 - (strands.length - 1 - i) * -gap - strands.length * gap;
      const r = 26;
      svg.append(...twig(`M-10 ${strand.from}H${x - r}Q${x} ${strand.from} ${x} ${strand.from + r}V${strand.end - r}Q${x} ${strand.end} ${x - r} ${strand.end}H-10`, strand.kind));
    });
  } else {
    const left = rod.querySelector(".tine").getBoundingClientRect().right - box.left;
    const right = rod.querySelector(".stem").getBoundingClientRect().left - box.left;
    const join = left + (right - left) * .56;
    const leave = left + (right - left) * .74;
    const middle = ends.reduce((sum, y) => sum + y, 0) / ends.length;
    const lane = (strand) => middle + (lanes.indexOf(strand) - (lanes.length - 1) / 2) * gap;
    for (const strand of strands) {
      const y = lane(strand);
      svg.append(...twig(
        `M-10 ${strand.from}H${left - 40}C${left + (join - left) * .5} ${strand.from} ${join - (join - left) * .45} ${y} ${join} ${y}` +
        `H${leave}C${(leave + right) / 2} ${y} ${(leave + right) / 2} ${strand.end} ${right} ${strand.end}H${width + 10}`, strand.kind));
      top.push(y);
    }
    const under = Math.max(...top) + 4;
    svg.append(catkin(join + 4, under, 74, 5), catkin(join + 26, under, 98, -3), catkin(join + 47, under, 60, -8));
  }
  const first = rod.querySelector(lists.merged + " li");
  if (first) svg.append(flower(width - (narrow.matches ? 100 : 34), ends[0] - 9));
}

function show(index) {
  current = index;
  const search = searches[index];
  for (const [kind, selector] of Object.entries(lists)) {
    // Word joiners keep model codes, such as LX-900, on one line.
    const items = search[kind].map((name) => Object.assign(document.createElement("li"), { textContent: name.replace("-", "\u2060-\u2060") }));
    if (!items.length) {
      const none = Object.assign(document.createElement("li"), { className: "none", lang: "en", textContent: "No product has these words" });
      items.push(none);
    }
    rod.querySelector(selector).replaceChildren(...items);
  }
  document.getElementById("why").textContent = search.why;
  draw();
  svg.classList.remove("grow");
  svg.getBoundingClientRect();
  svg.classList.add("grow");
}

document.querySelectorAll("[name=q]").forEach((input) => {
  input.addEventListener("change", () => show(Number(input.value)));
});
show(Number(document.querySelector("[name=q]:checked").value));
new ResizeObserver(draw).observe(rod);
document.fonts.ready.then(draw);

const fields = document.getElementById("fields");
fields.addEventListener("click", (event) => {
  const button = event.target.closest("button");
  if (!button) return;
  for (const other of fields.children) other.setAttribute("aria-pressed", other === button);
  for (const mark of document.querySelectorAll("mark")) mark.classList.toggle("on", mark.dataset.f === button.dataset.f);
});

for (const button of document.querySelectorAll(".copy")) {
  const status = button.closest("div").querySelector(".copied");
  button.addEventListener("click", async () => {
    const commands = document.getElementById("commands");
    try {
      await navigator.clipboard.writeText(commands.textContent.trim() + "\n");
      status.textContent = "Copied. Paste it in the terminal of your server.";
    } catch {
      commands.focus();
      getSelection().selectAllChildren(commands);
      status.textContent = "Your browser did not allow copying. The commands are selected: copy them with your keyboard.";
    }
  });
}
