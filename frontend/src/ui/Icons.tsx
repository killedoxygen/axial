import type { CSSProperties, JSX } from 'preact';
import {
  Activity,
  Archive,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Box,
  Camera,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  Clock,
  Compass,
  Copy,
  Download,
  Ellipsis,
  Folder,
  Globe,
  Headphones,
  House,
  Image,
  Info,
  Keyboard,
  Layers,
  Maximize2,
  Minus,
  Music2,
  Palette,
  Pencil,
  Play,
  Plus,
  Power,
  Puzzle,
  RefreshCw,
  RotateCcw,
  Search,
  Settings,
  ShieldCheck,
  ShieldUser,
  Shirt,
  SkipForward,
  SlidersHorizontal,
  Square,
  Tag,
  Terminal,
  Trash2,
  Undo2,
  User,
  Volume2,
  VolumeX,
  X,
  createLucideIcon,
  type LucideIcon,
} from 'lucide-preact';

/** Lucide has no note that is crossed out. */
const MusicOff = createLucideIcon('music-off', [
  ['circle', { cx: '8', cy: '18', r: '4', key: 'head' }],
  ['path', { d: 'M12 18v-6', key: 'stem' }],
  ['path', { d: 'M12 6.5V2l7 4', key: 'flag' }],
  ['path', { d: 'm2 2 20 20', key: 'slash' }],
]);

/** One solid square: Lucide's stands inside a second one. */
const Stop = createLucideIcon('stop', [
  ['rect', { x: '5', y: '5', width: '14', height: '14', rx: '3', fill: 'currentColor', stroke: 'none', key: 'stop' }],
]);

const REGISTRY = {
  activity: Activity,
  archive: Archive,
  'arrow-left': ArrowLeft,
  'arrow-right': ArrowRight,
  'arrow-up': ArrowUp,
  camera: Camera,
  check: Check,
  'check-circle': CircleCheck,
  'chevron-left': ChevronLeft,
  'chevron-right': ChevronRight,
  'chevron-down': ChevronDown,
  'chevron-up': ChevronUp,
  'circle-dashed': CircleDashed,
  clock: Clock,
  compass: Compass,
  copy: Copy,
  cube: Box,
  dots: Ellipsis,
  download: Download,
  edit: Pencil,
  expand: Maximize2,
  folder: Folder,
  globe: Globe,
  headphones: Headphones,
  home: House,
  image: Image,
  info: Info,
  alert: CircleAlert,
  keyboard: Keyboard,
  minus: Minus,
  music: Music2,
  'music-off': MusicOff,
  palette: Palette,
  puzzle: Puzzle,
  play: Play,
  'player-skip': SkipForward,
  plus: Plus,
  power: Power,
  rectangle: Square,
  refresh: RefreshCw,
  reset: RotateCcw,
  search: Search,
  settings: Settings,
  sliders: SlidersHorizontal,
  'shield-check': ShieldCheck,
  'shield-person': ShieldUser,
  shirt: Shirt,
  stack: Layers,
  stop: Stop,
  tag: Tag,
  terminal: Terminal,
  trash: Trash2,
  undo: Undo2,
  user: User,
  volume: Volume2,
  'volume-off': VolumeX,
  x: X,
} as const satisfies Record<string, LucideIcon>;

export type IconName = keyof typeof REGISTRY;

export interface IconProps {
  name: IconName;
  size?: number;
  stroke?: number;
  color?: string;
  style?: CSSProperties;
}

export function Icon({ name, size = 18, stroke = 2, color = 'currentColor', style }: IconProps): JSX.Element {
  const Component = REGISTRY[name];
  return (
    <Component size={size} strokeWidth={stroke} color={color} aria-hidden={true} focusable="false" style={style} />
  );
}

/** What is printed on a key, by the key's name; a Mac prints its modifiers too. Drawn solid on a grid of 12 pixels:
 * a line icon this small looks like a character of the text beside it. */
const KEY_MARKS = {
  Enter: { solid: 'M9.75 2.75h.5V6A1.25 1.25 0 0 1 9 7.25H5v2L2.25 7 5 4.75v2h4A.75.75 0 0 0 9.75 6z' },
  ArrowUp: { solid: 'M6 4l3 4H3z' },
  ArrowDown: { solid: 'M6 8L3 4h6z' },
  ArrowLeft: { solid: 'M4 6l4-3v6z' },
  ArrowRight: { solid: 'M8 6L4 9V3z' },
  command: {
    line: 'M4.25 4.25h3.5v3.5h-3.5zV2.75a1.5 1.5 0 1 0-1.5 1.5zM7.75 4.25h1.5a1.5 1.5 0 1 0-1.5-1.5zM7.75 7.75v1.5a1.5 1.5 0 1 0 1.5-1.5zM4.25 7.75h-1.5a1.5 1.5 0 1 0 1.5 1.5z',
  },
  shift: { solid: 'M6 2l4 4.25H7.75V9.5h-3.5V6.25H2z' },
  option: { line: 'M1.75 3h2.5l3.5 6h2.5M7.75 3h2.5' },
  control: { line: 'M3 7.25l3-3 3 3' },
} satisfies Record<string, { solid?: string; line?: string }>;

type KeyMarkName = keyof typeof KEY_MARKS;

export const isKeyMark = (key: string): key is KeyMarkName => key in KEY_MARKS;

export function KeyMark({ name }: { name: KeyMarkName }): JSX.Element {
  const { solid, line }: { solid?: string; line?: string } = KEY_MARKS[name];
  return (
    <svg class="cp-key-mark" viewBox="0 0 12 12" aria-hidden="true">
      {line && <path d={line} />}
      {solid && <path d={solid} fill="currentColor" />}
    </svg>
  );
}
