import { getCurrentWindow } from "@tauri-apps/api/window";
import { render } from "@solidjs/web";
import "@fontsource-variable/newsreader";
import "./styles.css";
import "./familiars/index.css";
import App from "./App";
import Dock from "./Dock";
import QuickAsk from "./QuickAsk";
import PointChat from "./PointChat";
import { startThemes } from "./themeStore";

startThemes();

const label = getCurrentWindow().label;
document.documentElement.classList.toggle("dock-window", label === "dock");
document.documentElement.classList.toggle("quick-window", label === "quick");
document.documentElement.classList.toggle("point-window", label === "point");
render(() => (label === "point" ? <PointChat /> : label === "dock" ? <Dock /> : label === "quick" ? <QuickAsk /> : <App />), document.getElementById("root")!);
