// The observatory's only script, served by it: shows what a chart holds
// where the pointer is, with a line across. Every number is in the page
// already (each bucket's <title>); without this script the browser shows
// the same words on hover.
"use strict";

document.querySelectorAll("figure.chart").forEach((figure) => {
  const svg = figure.querySelector("svg");
  const cross = figure.querySelector("line.cross");
  const plot = figure.querySelector(".plot");
  if (!svg || !cross || !plot) return;
  const tip = document.createElement("div");
  tip.className = "tip";
  tip.hidden = true;
  plot.appendChild(tip);
  // The words move from each <title> to the tip, so that the browser's
  // own tooltip does not show them twice.
  figure.querySelectorAll("rect.hit").forEach((rect) => {
    const title = rect.querySelector("title");
    if (!title) return;
    rect.dataset.tip = title.textContent;
    title.remove();
    rect.addEventListener("pointerenter", () => {
      const x = Number(rect.getAttribute("x")) + Number(rect.getAttribute("width")) / 2;
      cross.setAttribute("x1", x);
      cross.setAttribute("x2", x);
      figure.classList.add("on");
      const box = svg.getBoundingClientRect();
      const width = Number(svg.viewBox.baseVal.width) || box.width;
      tip.textContent = rect.dataset.tip;
      tip.style.left = `${svg.offsetLeft + (x / width) * box.width}px`;
      tip.style.top = `${svg.offsetTop}px`;
      tip.hidden = false;
    });
  });
  svg.addEventListener("pointerleave", () => {
    figure.classList.remove("on");
    tip.hidden = true;
  });
});
