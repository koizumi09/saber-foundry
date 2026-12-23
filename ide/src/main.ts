import { mount } from "svelte";
import App from "./App.svelte";
import "@xyflow/svelte/dist/style.css";
import "./app.css";

const target = document.getElementById("app");
if (!target) {
  throw new Error("Missing #app mount point");
}

mount(App, { target });
