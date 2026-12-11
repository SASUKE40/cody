const root = document.documentElement;
const theme = document.querySelector(".theme");
let dark = matchMedia("(prefers-color-scheme: dark)").matches;
try {
  const saved = localStorage.getItem("cody-theme");
  if (saved) dark = saved === "dark";
} catch { /* Storage may be disabled. */ }

function showTheme() {
  root.classList.toggle("dark", dark);
  theme.setAttribute("aria-pressed", String(dark));
}
showTheme();
theme.hidden = false;
theme.addEventListener("click", () => {
  dark = !dark;
  showTheme();
  try {
    localStorage.setItem("cody-theme", dark ? "dark" : "light");
  } catch { /* Keep the in-page setting. */ }
});

for (const group of document.querySelectorAll('[role="group"]')) {
  const buttons = group.querySelectorAll("button");
  function select(current) {
    for (const button of buttons) {
      const panel = document.getElementById(button.getAttribute("aria-controls"));
      panel.hidden = button !== current;
      button.setAttribute("aria-pressed", String(button === current));
    }
  }
  select(buttons[0]);
  for (const button of buttons) button.addEventListener("click", () => select(button));
}
root.classList.add("ready");

const statusText = document.querySelector("#status");
let hideStatus;
for (const command of document.querySelectorAll(".command")) {
  const code = command.querySelector("code");
  const button = document.createElement("button");
  button.setAttribute("aria-label", "Copy command");
  button.innerHTML = '<svg aria-hidden="true"><use href="#copy"/></svg>';
  const icon = button.querySelector("use");
  let reset;
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(code.textContent);
      statusText.classList.remove("error");
      statusText.textContent = "Copied";
      icon.setAttribute("href", "#check");
      clearTimeout(reset);
      reset = setTimeout(() => icon.setAttribute("href", "#copy"), 2000);
    } catch {
      icon.setAttribute("href", "#copy");
      window.getSelection().selectAllChildren(code);
      statusText.classList.add("error");
      statusText.textContent = "Copy the selected command manually.";
    }
    clearTimeout(hideStatus);
    hideStatus = setTimeout(() => {
      statusText.textContent = "";
      statusText.classList.remove("error");
    }, 2500);
  });
  command.append(button);
}
