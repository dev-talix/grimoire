import { render } from "@solidjs/web";
import "@fontsource-variable/newsreader";
import App from "./App";
import { native } from "./native";
import OpenInApp from "./OpenInApp";
import "./phone.css";

render(() => (!native && location.pathname === "/pair" ? <OpenInApp /> : <App />), document.getElementById("root")!);
