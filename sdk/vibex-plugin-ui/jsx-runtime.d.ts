import type { UiChild, UiElement } from "./index.d.ts";

export function Fragment(props?: { children?: UiChild }): UiChild;
export function jsx(type: unknown, props?: Record<string, unknown>, key?: string | number): UiElement;
export function jsxs(type: unknown, props?: Record<string, unknown>, key?: string | number): UiElement;
export function jsxDEV(
  type: unknown,
  props?: Record<string, unknown>,
  key?: string | number,
): UiElement;

export namespace JSX {
  export type Element = UiElement;
  export interface ElementChildrenAttribute {
    children: {};
  }
  export interface IntrinsicElements {
    [elemName: string]: Record<string, unknown>;
  }
}
