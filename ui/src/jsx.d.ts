// weener renders with Steam's React through its own `h` factory; element props are untyped.
declare namespace JSX {
  interface IntrinsicElements {
    [name: string]: any;
  }
  type Element = any;
}
