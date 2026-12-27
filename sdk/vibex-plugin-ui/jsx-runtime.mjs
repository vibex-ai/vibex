/**
 * Lightweight JSX/TSX runtime for `@vibex-ai/ui` (and `@vibex/ui`) components.
 *
 * Allows external plugin authors to write standard TypeScript + TSX components
 * (`"jsx": "react-jsx"`, `"jsxImportSource": "@vibex-ai/ui"`) and compile them
 * directly into Vibex host UI calls with zero React runtime overhead.
 */
export function Fragment(props) {
  return props?.children ?? null;
}

export function jsx(type, props, key) {
  const nextProps = key !== undefined ? { ...props, key } : props ?? {};
  if (typeof type === "function") {
    return type(nextProps);
  }
  return { __vibexElement: true, type, props: nextProps };
}

export const jsxs = jsx;
export const jsxDEV = jsx;
