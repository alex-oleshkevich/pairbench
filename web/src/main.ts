import { mount } from "svelte";
import App from "./App.svelte";
import "./app.css";
import "./notify.svelte";
import { applyTheme } from "./Settings.theme";
import { language } from "./words";

document.documentElement.lang = language;
applyTheme();
mount(App, { target: document.getElementById("app")! });
