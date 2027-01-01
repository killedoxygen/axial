import type { JSX } from 'preact';

export interface MicrosoftMarkProps {
  size?: number;
}

export function MicrosoftMark({ size = 16 }: MicrosoftMarkProps): JSX.Element {
  return (
    <img
      width={size}
      height={size}
      src="microsoft-auth-symbol.svg"
      alt=""
      aria-hidden="true"
      style={{ display: 'block', flexShrink: 0 }}
    />
  );
}
