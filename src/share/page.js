// Everything here is optional: without it the page still shows all it has.
for (const time of document.querySelectorAll("time")) {
  const date = new Date(time.dateTime);
  if (!isNaN(date)) time.textContent = date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

// The reels: tape moves from the left one to the right one.
const tape = document.querySelector(".tape");
const [left, right] = tape.querySelectorAll(".pack");
const wind = (part) => {
  // The area of the tape is what is constant, not the sum of the radii.
  const [empty, full] = [23 * 23, 39 * 39];
  left.style.r = Math.sqrt(full - (full - empty) * part) + "px";
  right.style.r = Math.sqrt(empty + (full - empty) * part) + "px";
};
const media = document.querySelector("main > audio, main > video");
if (media) {
  const turn = () => tape.classList.toggle("playing", !media.paused && !media.ended);
  for (const name of ["play", "playing", "pause", "ended"]) media.addEventListener(name, turn);
  for (const name of ["timeupdate", "seeked"]) {
    media.addEventListener(name, () => wind(media.duration > 0 ? Math.min(1, media.currentTime / media.duration) : 0));
  }
}

// Click a picture that had to be shrunk to see it at its real size.
for (const image of document.querySelectorAll("img.picture")) {
  const box = image.closest(".diagram, figure, main");
  const check = () => image.classList.toggle("zoomable", image.naturalWidth > image.clientWidth + 1);
  image.addEventListener("load", check);
  addEventListener("resize", check);
  check();
  image.addEventListener("click", () => {
    if (box.classList.contains("zoomed") || image.classList.contains("zoomable")) box.classList.toggle("zoomed");
  });
}

// A gallery: one picture at a time, back and forth.
const main = document.querySelector("main");
const figures = [...main.querySelectorAll("figure")];
if (figures.length > 1) {
  const nav = document.createElement("nav");
  const [back, count, next] = ["button", "span", "button"].map((tag) => nav.appendChild(document.createElement(tag)));
  back.textContent = "◀";
  next.textContent = "▶";
  let at = 0;
  let stop;
  const show = (index) => {
    const to = Math.max(0, Math.min(figures.length - 1, index));
    if (to !== at) {
      tape.classList.add("playing");
      clearTimeout(stop);
      stop = setTimeout(() => tape.classList.remove("playing"), 600);
    }
    at = to;
    figures.forEach((figure, i) => {
      figure.hidden = i !== at;
      figure.classList.remove("zoomed");
    });
    count.textContent = `${at + 1} / ${figures.length}`;
    back.disabled = at === 0;
    next.disabled = at === figures.length - 1;
    wind(at / (figures.length - 1));
    dispatchEvent(new Event("resize"));
  };
  back.addEventListener("click", () => show(at - 1));
  next.addEventListener("click", () => show(at + 1));
  addEventListener("keydown", (event) => {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: figures.length - 1 }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    show(to);
  });
  let start = null;
  main.addEventListener("touchstart", (event) => { start = event.touches.length === 1 ? event.touches[0] : null; }, { passive: true });
  main.addEventListener("touchend", (event) => {
    if (!start || figures[at].classList.contains("zoomed")) return;
    const end = event.changedTouches[0];
    const [dx, dy] = [end.clientX - start.clientX, end.clientY - start.clientY];
    if (Math.abs(dx) > 50 && Math.abs(dx) > 2 * Math.abs(dy)) show(at - Math.sign(dx));
    start = null;
  });
  main.prepend(nav);
  show(0);
}
