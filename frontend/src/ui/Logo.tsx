import type { CSSProperties, JSX } from 'preact';

import brandMark from '../../../assets/brand-mark.json';

const viewBox = brandMark.view_box.join(' ');

export function Logo({
  className,
  size = 32,
  style,
}: {
  className?: string;
  size?: number;
  style?: CSSProperties;
}): JSX.Element {
  return (
    <svg
      class={className ? `cp-mark ${className}` : 'cp-mark'}
      width={size}
      height={size}
      viewBox={viewBox}
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      focusable="false"
      style={{ width: `${size}px`, height: `${size}px`, ...style }}
    >
      <g class="cp-mark-left">
        <path fill={brandMark.color} d={brandMark.paths.left_gills} />
      </g>
      <g class="cp-mark-right">
        <path fill={brandMark.color} d={brandMark.paths.right_gills} />
      </g>
      <g class="cp-mark-face">
        <path fill={brandMark.color} fillRule="evenodd" d={brandMark.paths.face} />
      </g>
    </svg>
  );
}
