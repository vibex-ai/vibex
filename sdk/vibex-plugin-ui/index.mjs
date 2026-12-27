/**
 * Local test/stub module for `@vibex-ai/ui`.
 *
 * Inside Vibex's QuickJS sandbox, the host injects the native GPUI-backed
 * `@vibex-ai/ui` (and `@vibex/ui`) virtual modules automatically; keep them
 * external in esbuild/Vite.
 */
function stubComponent(name) {
  return function VibexUiStub(props = {}) {
    return { __vibexElement: true, type: name, props };
  };
}

export const View = stubComponent("View");
export const Text = stubComponent("Text");
export const Scroll = stubComponent("Scroll");
export const Overlay = stubComponent("Overlay");
export const Image = stubComponent("Image");
export const List = stubComponent("List");
export const Canvas = stubComponent("Canvas");
export const Button = stubComponent("Button");
export const Input = stubComponent("Input");
export const Tabs = stubComponent("Tabs");
export const Tab = stubComponent("Tab");
export const Select = stubComponent("Select");
export const Switch = stubComponent("Switch");
export const Checkbox = stubComponent("Checkbox");
export const Progress = stubComponent("Progress");
export const DataTable = stubComponent("DataTable");
export const Tree = stubComponent("Tree");
export const TextView = stubComponent("TextView");
export const Editor = stubComponent("Editor");
export const DiffView = stubComponent("DiffView");
export const Dialog = stubComponent("Dialog");
export const Sheet = stubComponent("Sheet");
export const Popover = stubComponent("Popover");
export const Tooltip = stubComponent("Tooltip");

export function signal(initial) {
  let value = initial;
  const read = () => value;
  read.set = (next) => {
    value = next;
  };
  read.update = (fn) => {
    value = fn(value);
  };
  return read;
}

export function computed(fn) {
  return () => fn();
}

export function effect(fn) {
  const dispose = fn();
  return typeof dispose === "function" ? dispose : () => {};
}

export function batch(fn) {
  return fn();
}

export function cleanup(_fn) {}

export function mount(_app, _props) {
  return () => {};
}

export function token(name) {
  return `var(--${name})`;
}

export function reduceMotion() {
  return false;
}
