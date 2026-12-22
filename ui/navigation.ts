import { refreshPrintLog } from "./print-log.ts";

export function showPane(name: string): void {
  document.querySelectorAll<HTMLElement>(".nav-item").forEach((item) => {
    const active = item.dataset.pane === name;
    item.classList.toggle("active", active);
    if (active) item.setAttribute("aria-current", "page");
    else item.removeAttribute("aria-current");
  });
  document.querySelectorAll<HTMLElement>(".pane").forEach((pane) => {
    const active = pane.dataset.pane === name;
    pane.classList.toggle("active", active);
    pane.hidden = !active;
  });
  if (name === "prints") {
    refreshPrintLog().catch((e) => console.error(e));
  }
}

export function bindNavigation(): void {
  document.querySelectorAll<HTMLElement>(".nav-item").forEach((item) => {
    item.addEventListener("click", () => {
      const name = item.dataset.pane;
      if (name) showPane(name);
    });
  });
}
