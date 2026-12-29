import { mount } from "svelte";
import App from "./App.svelte";
import "./app.css";
import "./notify.svelte";
import { applyTheme } from "./Settings.theme";

applyTheme();
mount(App, { target: document.getElementById("app")! });
