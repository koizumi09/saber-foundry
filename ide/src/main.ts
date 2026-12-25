import { mount } from "svelte";
import App from "./App.svelte";
import "@xyflow/svelte/dist/style.css";
import "material-symbols/rounded.css";
import "./themes.css";
import "./app.css";
import { initializeTheme } from "./lib/theme";

initializeTheme();

const target = document.getElementById("app");
if (!target) {
  throw new Error("Missing #app mount point");
}

mount(App, { target });
