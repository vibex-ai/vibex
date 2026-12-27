/**
 * TypeScript declarations for `@vibex-ai/ui` — native GPUI-backed UI primitives
 * and reactive signals injected by the Vibex plugin host.
 *
 * Mark `"@vibex-ai/ui"`, `"@vibex-ai/ui/*"`, `"@vibex/ui"`, and `"@vibex/ui/*"`
 * as external in your bundler so the bundle imports Vibex's host-injected
 * native UI modules directly at runtime.
 */

export type UiChild = string | number | boolean | null | undefined | UiElement | UiChild[] | (() => UiChild);

export interface UiElement {
  readonly __vibexElement?: true;
  type?: unknown;
  props?: Record<string, unknown>;
}

export interface UiStyle {
  flexDirection?: "row" | "column";
  alignItems?: "start" | "center" | "end" | "stretch";
  justifyContent?: "start" | "center" | "end" | "between" | "around";
  gap?: number;
  padding?: number;
  paddingX?: number;
  paddingY?: number;
  margin?: number;
  width?: number | string;
  height?: number | string;
  flex?: number;
  flexGrow?: number;
  flexWrap?: "nowrap" | "wrap";
  borderRadius?: number;
  backgroundColor?: unknown;
  color?: unknown;
  borderColor?: unknown;
  borderWidth?: number;
  fontSize?: number;
  fontWeight?: number | string;
  opacity?: number;
  [key: string]: unknown;
}

export interface UiCommonProps {
  id?: string;
  key?: string | number;
  style?: UiStyle;
  children?: UiChild;
  onClick?: () => void;
  [key: string]: unknown;
}

export interface Signal<T> {
  (): T;
  set(value: T): void;
  update(updater: (prev: T) => T): void;
}

export type UiComponent<P = UiCommonProps> = (props?: P) => UiElement;

export const View: UiComponent<UiCommonProps>;
export const Text: UiComponent<UiCommonProps & { text?: string }>;
export const Scroll: UiComponent<UiCommonProps>;
export const Overlay: UiComponent<UiCommonProps>;
export const Image: UiComponent<UiCommonProps & { src?: string; alt?: string }>;
export const List: UiComponent<UiCommonProps & { items?: unknown[]; renderItem?: (item: unknown, index: number) => UiChild }>;
export const Canvas: UiComponent<UiCommonProps>;
export const Button: UiComponent<UiCommonProps & { label?: string; variant?: "primary" | "secondary" | "ghost" | "danger"; disabled?: boolean; onClick?: () => void }>;
export const Input: UiComponent<UiCommonProps & { value?: string; placeholder?: string; onChange?: (value: string) => void; onSubmit?: (value: string) => void }>;
export const Tabs: UiComponent<UiCommonProps & { active?: string; onChange?: (id: string) => void }>;
export const Tab: UiComponent<UiCommonProps & { id?: string; label?: string }>;
export const Select: UiComponent<UiCommonProps & { value?: string; options?: Array<{ label: string; value: string }>; onChange?: (value: string) => void }>;
export const Switch: UiComponent<UiCommonProps & { checked?: boolean; label?: string; onChange?: (checked: boolean) => void }>;
export const Checkbox: UiComponent<UiCommonProps & { checked?: boolean; label?: string; onChange?: (checked: boolean) => void }>;
export const Progress: UiComponent<UiCommonProps & { value?: number; max?: number }>;
export const DataTable: UiComponent<UiCommonProps & { columns?: unknown[]; rows?: unknown[] }>;
export const Tree: UiComponent<UiCommonProps>;
export const TextView: UiComponent<UiCommonProps & { content?: string; markdown?: boolean }>;
export const Editor: UiComponent<UiCommonProps & { value?: string; language?: string; readOnly?: boolean; onChange?: (value: string) => void }>;
export const DiffView: UiComponent<UiCommonProps & { before?: string; after?: string; language?: string }>;
export const Dialog: UiComponent<UiCommonProps & { open?: boolean; title?: string; onClose?: () => void }>;
export const Sheet: UiComponent<UiCommonProps & { open?: boolean; title?: string; onClose?: () => void }>;
export const Popover: UiComponent<UiCommonProps>;
export const Tooltip: UiComponent<UiCommonProps & { content?: string }>;

export function signal<T>(initial: T): Signal<T>;
export function signal<T = undefined>(): Signal<T | undefined>;
export function computed<T>(fn: () => T): () => T;
export function effect(fn: () => void | (() => void)): void;
export function batch<T>(fn: () => T): T;
export function cleanup(fn: () => void): void;
export function mount(app: unknown, props?: Record<string, unknown>): () => void;
export function token(name: string): unknown;
export function reduceMotion(): boolean;
