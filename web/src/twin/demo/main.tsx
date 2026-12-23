import { createRoot } from "react-dom/client";
import { WasmEngine } from "../engine";
import "../twin.css";
import { TwinApp } from "../ui/TwinApp";

const root = document.getElementById("app");
if (root) {
  document.getElementById("first")?.remove();
  createRoot(root).render(<TwinApp engine={new WasmEngine("./engine.js")} />);
}
