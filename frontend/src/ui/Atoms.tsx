import type { Tone } from '../generated/Tone';
import type { JSX, ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';
import type { SoundKind } from '../app/sound';
import { Face, type FaceTone } from './Face';
import { glideThumb, settleWidth } from './motion';
import { Icon, type IconName } from './Icons';

type ChipTone = Tone | 'neutral' | 'accent' | 'bare';
type BtnVariant = 'primary' | 'secondary' | 'soft' | 'off' | 'ghost' | 'danger';
type BtnSize = 'sm' | 'md' | 'lg';

export function Button({
  children,
  variant = 'primary',
  size = 'md',
  icon,
  trailing,
  onClick,
  style,
  disabled,
  full,
  title,
  buttonRef,
  sound,
  pressed,
  busy,
  progress,
  type = 'button',
}: {
  children?: ComponentChildren;
  variant?: BtnVariant;
  size?: BtnSize;
  icon?: IconName;
  trailing?: ComponentChildren;
  onClick?: (e: MouseEvent) => void;
  style?: JSX.CSSProperties;
  disabled?: boolean;
  full?: boolean;
  title?: string;
  buttonRef?: { current: HTMLButtonElement | null } | ((button: HTMLButtonElement | null) => void);
  sound?: SoundKind | false;
  pressed?: boolean;
  /** Still working: the ring stands in for the icon, and with `progress` (0 to 100) shows how far. */
  busy?: boolean;
  progress?: number | null;
  type?: 'button' | 'submit';
}): JSX.Element {
  const cls = `cp-btn cp-btn--${size} cp-btn--${variant}${full ? ' cp-btn--full' : ''}`;
  return (
    <button
      ref={buttonRef}
      type={type}
      class={cls}
      onClick={disabled ? undefined : onClick}
      disabled={disabled}
      style={style}
      title={title}
      aria-pressed={pressed}
      data-sound={sound || undefined}
      data-sound-silent={sound === false ? 'true' : undefined}
    >
      {busy ? <Ring progress={progress} /> : icon && <Icon name={icon} size={16} stroke={1.8} />}
      {children != null && <span>{children}</span>}
      {trailing}
    </button>
  );
}

/** A solid action with its menu joined on as a darker cap. While it is busy both halves keep their colour. */
export function SplitButton({
  children,
  label,
  menuLabel,
  onMenu,
  size = 'md',
  variant = 'primary',
  busy,
  ...button
}: {
  children: ComponentChildren;
  /** Names the pair. */
  label: string;
  menuLabel: string;
  onMenu: (e: MouseEvent) => void;
  size?: BtnSize;
  variant?: 'primary' | 'secondary';
  busy?: boolean;
} & Pick<
  Parameters<typeof Button>[0],
  'icon' | 'progress' | 'trailing' | 'disabled' | 'sound' | 'onClick'
>): JSX.Element {
  return (
    <div
      class={`cp-split cp-split--${size} cp-split--${variant}`}
      role="group"
      aria-label={label}
      data-busy={busy || undefined}
    >
      <Button size={size} variant={variant} busy={busy} buttonRef={(main) => settleWidth(main)} {...button}>
        {children}
      </Button>
      <button
        type="button"
        class="cp-split-cap"
        aria-label={menuLabel}
        aria-haspopup="menu"
        disabled={busy}
        onClick={onMenu}
      >
        <Icon name="chevron-down" size={14} stroke={2.3} />
      </button>
    </div>
  );
}

export function IconButton({
  icon,
  onClick,
  size = 32,
  active,
  style,
  tooltip,
  disabled,
  danger,
  variant,
  class: extra,
}: {
  icon: IconName;
  onClick?: (e: MouseEvent) => void;
  size?: number;
  active?: boolean;
  style?: JSX.CSSProperties;
  tooltip?: string;
  disabled?: boolean;
  danger?: boolean;
  variant?: 'overlay';
  class?: string;
}): JSX.Element {
  const inner = Math.round(size / 2);
  const cls = `cp-ibtn${active ? ' cp-ibtn--active' : ''}${danger ? ' cp-ibtn--danger' : ''}${variant ? ` cp-ibtn--${variant}` : ''}${extra ? ` ${extra}` : ''}`;
  return (
    <button
      class={cls}
      onClick={disabled ? undefined : onClick}
      title={tooltip}
      aria-label={tooltip}
      disabled={disabled}
      style={{ width: size, height: size, ...style }}
    >
      <Icon name={icon} size={inner} stroke={1.8} />
    </button>
  );
}

/** A fact, never a status. */
export function Chip({
  children,
  tone = 'neutral',
  icon,
  title,
}: {
  children?: ComponentChildren;
  tone?: ChipTone;
  icon?: IconName;
  title?: string;
}): JSX.Element {
  const look = tone === 'mute' ? 'neutral' : tone;
  const cls = `cp-chip${look !== 'neutral' ? ` cp-chip--${look}` : ''}`;
  return (
    <span class={cls} title={title}>
      {icon && <Icon name={icon} size={11} stroke={2} />}
      {children}
    </span>
  );
}

/** How many, beside the words it counts, in their colour. With a `label` it is also read out as it changes. */
export function Count({ children, label }: { children: number; label?: string }): JSX.Element {
  return (
    <span class="cp-count" aria-live={label ? 'polite' : undefined} aria-label={label}>
      {children}
    </span>
  );
}

const RING =
  'M8 1.75H10.1A4.15 4.15 0 0 1 14.25 5.9V10.1A4.15 4.15 0 0 1 10.1 14.25H5.9A4.15 4.15 0 0 1 1.75 10.1V5.9A4.15 4.15 0 0 1 5.9 1.75Z';

/**
 * Still going. With `progress` (0 to 100) the stroke runs clockwise from the top; without it a short stroke travels
 * round. With `edge` (its holder's corner radius) it is drawn slim along the holder's own edge instead of beside it.
 */
export function Ring({
  progress,
  size = 16,
  edge,
}: {
  progress?: number | null;
  size?: number;
  edge?: number;
}): JSX.Element {
  const busy = progress == null || !Number.isFinite(progress);
  const run = { pathLength: 100, 'stroke-dasharray': busy ? '26 74' : `${Math.max(0, Math.min(100, progress))} 100` };
  const inset = 0.75;
  return (
    <svg
      class="cp-ring"
      data-busy={busy || undefined}
      data-edge={edge != null || undefined}
      width={size}
      height={size}
      viewBox={edge != null ? `0 0 ${size} ${size}` : '0 0 16 16'}
      fill="none"
      stroke="currentColor"
      stroke-width={edge != null ? inset * 2 : size >= 20 ? 1.9 : 2.2}
      stroke-linecap="round"
      aria-hidden="true"
    >
      {edge != null ? (
        <>
          <rect
            class="cp-ring-track"
            x={inset}
            y={inset}
            width={size - 2 * inset}
            height={size - 2 * inset}
            rx={edge - inset}
          />
          <rect
            class="cp-ring-run"
            x={inset}
            y={inset}
            width={size - 2 * inset}
            height={size - 2 * inset}
            rx={edge - inset}
            {...run}
          />
        </>
      ) : (
        <>
          <path class="cp-ring-track" d={RING} />
          <path class="cp-ring-run" d={RING} {...run} />
        </>
      )}
    </svg>
  );
}

/** A word with the face (how it ended) or the ring (still going) beside it. */
export function Status({
  children,
  busy,
  tone,
}: {
  children: ComponentChildren;
  busy?: boolean;
  tone?: FaceTone;
}): JSX.Element {
  return (
    <span class="cp-status" data-tone={tone}>
      {busy ? <Ring size={14} /> : tone && <Face tone={tone} size={24} />}
      {children}
    </span>
  );
}

/**
 * What a page has to say. The face leads the first line, and all that follows starts at the same edge as the face.
 * Everything to press is one group at the other edge, so it is never mistaken for part of the text.
 */
export function Notice({
  tone = 'info',
  title,
  children,
  actions,
  details,
  onDismiss,
  role,
  alarm,
  class: cls,
}: {
  tone?: Tone | 'accent';
  title?: ComponentChildren;
  children?: ComponentChildren;
  actions?: ComponentChildren;
  /** What stands behind it, for those who ask. */
  details?: ComponentChildren;
  onDismiss?: () => void;
  role?: 'alert' | 'status';
  /** Something broke, and that has to be seen before anything else on the page. */
  alarm?: boolean;
  class?: string;
}): JSX.Element {
  const [open, setOpen] = useState(false);
  return (
    <section
      class={cls ? `cp-notice ${cls}` : 'cp-notice'}
      data-tone={tone}
      data-alarm={alarm || undefined}
      role={role}
      aria-live={role ? undefined : 'polite'}
    >
      <div class="cp-notice-main">
        <div class="cp-notice-words">
          <Face tone={tone} size={alarm ? 36 : 28} />
          {title != null && <strong>{title}</strong>}
          {children != null && <div class="cp-notice-copy">{children}</div>}
        </div>
        {actions != null && <div class="cp-notice-acts">{actions}</div>}
      </div>
      {(details != null || onDismiss) && (
        <div class="cp-notice-tools">
          {details != null && (
            <IconButton
              icon="info"
              size={28}
              active={open}
              tooltip={open ? 'Hide details' : 'Show details'}
              onClick={() => setOpen(!open)}
            />
          )}
          {onDismiss && <IconButton icon="x" size={28} tooltip="Dismiss" onClick={onDismiss} />}
        </div>
      )}
      {open && <div class="cp-notice-log">{details}</div>}
    </section>
  );
}

/** Nothing here: the mascot asleep, a line of what would be here, and the way to add it. */
export function Empty({
  title,
  children,
  actions,
  tone = 'mute',
}: {
  title: string;
  children?: ComponentChildren;
  actions?: ComponentChildren;
  tone?: 'mute' | 'err';
}): JSX.Element {
  return (
    <div class="cp-empty">
      <Face size={84} tone={tone} />
      <h2>{title}</h2>
      {children != null && <p>{children}</p>}
      {actions != null && <div class="cp-empty-actions">{actions}</div>}
    </div>
  );
}

export function Toggle({
  on,
  onChange,
  disabled,
  ariaLabel,
}: {
  on: boolean;
  onChange: () => void;
  disabled?: boolean;
  ariaLabel?: string;
}): JSX.Element {
  return (
    <button
      type="button"
      class="cp-toggle"
      data-on={on}
      role="switch"
      aria-checked={on}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={onChange}
    />
  );
}

/* Keys with a drawn form are shown by their icon; the glyphs are only how callers name them. */
const KEY_ICONS: Record<string, IconName> = {
  '↵': 'enter',
  '↑': 'arrow-up',
  '↓': 'arrow-down',
  '←': 'arrow-left',
  '→': 'arrow-right',
  '⌘': 'command',
  '⇧': 'shift',
  '⌥': 'option',
};

export function Kbd({ children }: { children: ComponentChildren }): JSX.Element {
  if (typeof children !== 'string') return <span class="cp-kbd">{children}</span>;
  const keys = [...children];
  const drawn = keys.some((key) => key in KEY_ICONS);
  return (
    <span class={keys.length === 1 ? 'cp-kbd cp-kbd--key' : 'cp-kbd'} aria-label={drawn ? children : undefined}>
      {drawn
        ? keys.map((key) => {
            const icon = KEY_ICONS[key];
            return icon ? <Icon name={icon} size={11} stroke={2.4} /> : key;
          })
        : children}
    </span>
  );
}

/** A key combination, one cap per key. */
export function Keys({ parts }: { parts: readonly string[] }): JSX.Element {
  return (
    <span class="cp-keys">
      {parts.map((part) => (
        <Kbd key={part}>{part}</Kbd>
      ))}
    </span>
  );
}

/** What the keys do, under a list that is walked with them. */
export function KeyLegend({
  keys,
}: {
  keys: ReadonlyArray<readonly [caps: readonly string[], does: string]>;
}): JSX.Element {
  return (
    <div class="cp-legend" aria-hidden="true">
      {keys.map(([caps, does]) => (
        <span key={does}>
          <Keys parts={caps} />
          {does}
        </span>
      ))}
    </div>
  );
}

export interface TabItem<T extends string> {
  id: T;
  label: string;
  icon: IconName;
  count?: number | null;
  disabled?: boolean;
  /** Why it is disabled, or more than the label says. */
  title?: string;
}

export function Tabs<T extends string>({
  tabs,
  active,
  onSelect,
  label,
  lead,
}: {
  tabs: ReadonlyArray<TabItem<T>>;
  active: T;
  onSelect: (id: T) => void;
  label?: string;
  /** The page's first line, where a title would stand. */
  lead?: boolean;
}): JSX.Element {
  return (
    <div class={lead ? 'cp-tabs cp-tabs--lead' : 'cp-tabs'} role="tablist" aria-label={label}>
      <span class="cp-thumb" aria-hidden="true" ref={(thumb) => glideThumb(thumb)} />
      {tabs.map((tab) => (
        <button
          key={tab.id}
          type="button"
          role="tab"
          aria-selected={active === tab.id}
          data-active={active === tab.id}
          title={tab.title ?? tab.label}
          disabled={tab.disabled}
          onClick={() => onSelect(tab.id)}
        >
          <span class="cp-tab-icon">
            <Icon name={tab.icon} size={15} stroke={1.8} />
          </span>
          <span class="cp-tab-label">{tab.label}</span>
          {tab.count != null && <Count>{tab.count}</Count>}
        </button>
      ))}
    </div>
  );
}

export function Meter({
  value,
  tone = 'accent',
  height = 4,
  style,
  ariaLabel,
}: {
  value: number;
  tone?: 'accent' | 'warn' | 'err';
  height?: number;
  style?: JSX.CSSProperties;
  ariaLabel?: string;
}): JSX.Element {
  const cls = tone === 'accent' ? 'cp-meter' : `cp-meter cp-meter--${tone}`;
  const finiteValue = Number.isFinite(value) ? value : 0;
  const boundedValue = Math.max(0, Math.min(100, finiteValue));
  return (
    <div
      class={cls}
      style={{ height, ...style }}
      role="progressbar"
      aria-label={ariaLabel}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(boundedValue)}
    >
      <span style={{ '--done': boundedValue / 100 }} />
    </div>
  );
}

export function Input({
  value,
  onChange,
  placeholder,
  icon,
  trailing,
  style,
  type = 'text',
  autoFocus,
  onKeyDown,
  onFocus,
  onBlur,
  inputRef,
  invalid,
  ariaLabel,
  lead,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  icon?: IconName;
  trailing?: ComponentChildren;
  style?: JSX.CSSProperties;
  type?: string;
  autoFocus?: boolean;
  onKeyDown?: (e: KeyboardEvent) => void;
  onFocus?: () => void;
  onBlur?: () => void;
  inputRef?: { current: HTMLInputElement | null };
  invalid?: boolean;
  ariaLabel?: string;
  /** The page's main field: one step taller. */
  lead?: boolean;
}): JSX.Element {
  return (
    <div class={lead ? 'cp-field cp-field--lead' : 'cp-field'} style={style} aria-invalid={invalid || undefined}>
      {invalid ? <Face tone="err" /> : icon && <Icon name={icon} size={15} />}
      <input
        ref={inputRef}
        type={type}
        value={value}
        autocomplete="off"
        spellcheck={false}
        autoFocus={autoFocus}
        onKeyDown={onKeyDown as any}
        onInput={(e: any) => onChange(e.currentTarget.value)}
        onFocus={onFocus}
        onBlur={onBlur}
        placeholder={placeholder}
        aria-label={ariaLabel}
      />
      {trailing}
    </div>
  );
}
