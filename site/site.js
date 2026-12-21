"use strict";

const galleryControls = document.querySelector("[data-gallery-controls]");
const galleryButtons = Array.from(galleryControls.querySelectorAll("button"));
const galleryShots = Array.from(document.querySelectorAll("[data-shot]"));

function selectScreenshot(button) {
  galleryButtons.forEach((choice) => {
    choice.setAttribute("aria-pressed", String(choice === button));
  });
  galleryShots.forEach((shot) => {
    shot.hidden = shot.id !== button.getAttribute("aria-controls");
  });
}

galleryButtons.forEach((button) => {
  button.addEventListener("click", () => selectScreenshot(button));
});
selectScreenshot(galleryButtons[0]);
galleryControls.hidden = false;

const filters = document.querySelector("[data-filters]");
const filterButtons = Array.from(filters.querySelectorAll("button"));
const entries = Array.from(document.querySelectorAll("[data-status]"));
const result = document.querySelector("[data-filter-result]");

filterButtons.forEach((button) => {
  button.addEventListener("click", () => {
    const filter = button.dataset.filter;
    filterButtons.forEach((choice) => {
      choice.setAttribute("aria-pressed", String(choice === button));
    });
    let shown = 0;
    entries.forEach((entry) => {
      entry.hidden = filter !== "all" && entry.dataset.status !== filter;
      if (!entry.hidden) shown += 1;
    });
    result.textContent = `${shown} roadmap ${shown === 1 ? "entry" : "entries"} shown`;
  });
});
filters.hidden = false;
