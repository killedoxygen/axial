/* Motion that CSS alone cannot do, as plain DOM so any component can use it. The rules of the motion itself
   (curves, times, where things enter from) stay in `base.css`. */

/** The item each thumb was last under, and where that was. */
const seated = new WeakMap<HTMLElement, { item: HTMLElement; at: string }>();

/**
 * Keeps a thumb under the active item of its track, so a choice glides from one item to the next instead of
 * blinking. Given as the thumb's `ref`: it runs after every render, and again whenever the track or an item
 * changes size. An item that grows takes its thumb along at once, so nothing ever stands outside it.
 */
export function glideThumb(thumb: HTMLElement | null): (() => void) | undefined {
  const track = thumb?.parentElement;
  if (!thumb || !track) return;
  const place = (): void => {
    const item = track.querySelector<HTMLElement>(':scope > [data-active="true"]');
    if (!item) {
      seated.delete(thumb);
      thumb.style.opacity = '0';
      return;
    }
    const box = [item.offsetLeft, item.offsetTop, item.offsetWidth, item.offsetHeight];
    const last = seated.get(thumb);
    const at = box.join();
    if (last?.item === item && last.at === at) return;
    seated.set(thumb, { item, at });
    const glides = last && last.item !== item;
    if (!glides) thumb.style.transition = 'none';
    thumb.style.opacity = '1';
    thumb.style.translate = `${box[0]}px ${box[1]}px`;
    thumb.style.width = `${box[2]}px`;
    thumb.style.height = `${box[3]}px`;
    if (!glides) {
      void thumb.offsetWidth;
      thumb.style.transition = '';
    }
  };
  place();
  const observer = new ResizeObserver(place);
  observer.observe(track);
  for (const item of track.children) if (item !== thumb) observer.observe(item);
  return () => observer.disconnect();
}

export const reduced = (): boolean => matchMedia('(prefers-reduced-motion: reduce)').matches;

/** The CSS minifier can turn 420ms into .42s. Web Animations always takes milliseconds. */
export function glideTiming(token: '--t-move' | '--t-size') {
  const style = getComputedStyle(document.documentElement);
  const time = style.getPropertyValue(token).trim();
  return {
    duration: parseFloat(time) * (time.endsWith('ms') ? 1 : 1000),
    easing: style.getPropertyValue('--ease-glide').trim(),
  };
}

/** A copy of an element that looks as it did: what canvases showed, what fields held, how far lists were scrolled. */
function copyOf(element: HTMLElement): { copy: HTMLElement; restoreScroll: () => void } {
  const copy = element.cloneNode(true) as HTMLElement;
  const live = [...element.querySelectorAll<HTMLElement>('canvas, input, textarea, [data-scrolls]')];
  const copies = copy.querySelectorAll<HTMLElement>('canvas, input, textarea, [data-scrolls]');
  live.forEach((source, index) => {
    const twin = copies[index];
    if (source instanceof HTMLCanvasElement && twin instanceof HTMLCanvasElement) {
      try {
        twin.getContext('2d')?.drawImage(source, 0, 0);
      } catch {
        // A canvas that cannot be read leaves blank.
      }
    } else if (twin && 'value' in source && 'value' in twin) {
      twin.value = source.value;
    }
  });
  copy.inert = true;
  copy.setAttribute('aria-hidden', 'true');
  copy.removeAttribute('id');
  // An exiting list must not receive the live list's keyboard focus or scroll.
  for (const child of copy.querySelectorAll('[id]')) {
    if (child instanceof HTMLElement) child.removeAttribute('id');
  }
  // Scroll offsets only hold once the copy is in the document.
  const restoreScroll = (): void =>
    live.forEach((source, index) => {
      if (source.scrollTop > 0 && copies[index]) copies[index].scrollTop = source.scrollTop;
    });
  return { copy, restoreScroll };
}

/** Lets a ghost leave by the stylesheet's `[data-leaving]` rule, then removes it and closes the gap it held. */
function leave(ghost: HTMLElement): void {
  ghost.dataset.leaving = 'true';
  const remove = (): void => {
    const parent = ghost.parentElement;
    ghost.remove();
    settleChildren(parent);
  };
  ghost.addEventListener('animationend', (event) => event.target === ghost && remove());
  // If the stylesheet gave it no exit, it still goes.
  window.setTimeout(remove, 400);
}

/**
 * Plays a surface's exit after it has been unmounted: an inert copy stands where it was, leaves, and removes
 * itself. Nothing has to stay mounted to animate out.
 */
export function leaveBehind(element: HTMLElement | null): void {
  if (!element?.isConnected || reduced()) return;
  const { copy, restoreScroll } = copyOf(element);
  element.after(copy);
  restoreScroll();
  leave(copy);
}

/** A page larger than this changes at once: copying it would cost more than the transition is worth. */
const VIEW_COPY_LIMIT = 3000;

/**
 * The same for a whole page. `route` wraps the page inside the scrolling view; its copy is laid over the view at
 * the scroll offset it had and fades, while the next page arrives underneath.
 */
export function leaveView(route: HTMLElement | null): void {
  const view = route?.parentElement;
  const page = route?.firstElementChild;
  if (!view || !(page instanceof HTMLElement) || reduced()) return;
  if (page.getElementsByTagName('*').length > VIEW_COPY_LIMIT) return;
  const { copy, restoreScroll } = copyOf(page);
  copy.style.translate = `0 ${-view.scrollTop}px`;
  const ghost = document.createElement('div');
  ghost.className = 'cp-view-ghost';
  ghost.style.cssText = `top:${view.offsetTop}px;left:${view.offsetLeft}px;width:${view.clientWidth}px;height:${view.clientHeight}px`;
  ghost.append(copy);
  view.after(ghost);
  restoreScroll();
  leave(ghost);
}

/** Where layout put an element in the document: unmoved by scrolling and by transforms still running. */
function placeInDocument(element: HTMLElement): { x: number; y: number } {
  let x = 0;
  let y = 0;
  for (let node: Element | null = element; node instanceof HTMLElement; node = node.offsetParent) {
    x += node.offsetLeft;
    y += node.offsetTop;
  }
  return { x, y };
}

const seats = new WeakMap<
  HTMLElement,
  { width: number; height: number; origin: { x: number; y: number }; at: WeakMap<Element, { x: number; y: number }> }
>();
/** More rows than this moving at once is a new list, not a rearrangement. */
const SETTLE_LIMIT = 60;

/**
 * Lets the items of a list glide to their new places when it is reordered or one of them goes, instead of
 * jumping. Given as the list's `ref`: it runs after every render, compares each child's place with the last one,
 * and moves by transform only. A list that changed width is being laid out again, not rearranged; nor is one
 * that kept its size while something outside it carried it, items and all, to a new place.
 */
export function settleChildren(list: HTMLElement | null): void {
  if (!list) return;
  const before = seats.get(list);
  // Called for a parent that never asked to be settled (a ghost's removal): nothing to do.
  if (!before && !list.hasAttribute('data-settles')) return;
  const at = new WeakMap<Element, { x: number; y: number }>();
  const moved: [HTMLElement, number, number][] = [];
  const origin = placeInDocument(list);
  for (const child of list.children) {
    if (!(child instanceof HTMLElement)) continue;
    const now =
      child.offsetParent === list
        ? { x: origin.x + child.offsetLeft, y: origin.y + child.offsetTop }
        : placeInDocument(child);
    at.set(child, now);
    const was = before?.at.get(child);
    if (was && (was.x !== now.x || was.y !== now.y)) moved.push([child, was.x - now.x, was.y - now.y]);
  }
  const width = list.offsetWidth;
  const height = list.offsetHeight;
  seats.set(list, { width, height, origin, at });
  if (!before || before.width !== width || moved.length === 0 || moved.length > SETTLE_LIMIT || reduced()) return;
  // Carried: same size, and every item that moved went exactly as far as the list itself did.
  const { x: fromX, y: fromY } = before.origin;
  if (before.height === height && moved.every(([, x, y]) => x === fromX - origin.x && y === fromY - origin.y)) return;
  const timing = glideTiming('--t-move');
  for (const [child, x, y] of moved) child.animate([{ translate: `${x}px ${y}px` }, { translate: '0 0' }], timing);
}

/** Where a part is seen in this frame, even mid-way, and how clearly. What its line cuts off is not seen. */
function seenAt(part: HTMLElement): { x: number; y: number; opacity: number } {
  const box = part.getBoundingClientRect();
  const line = part.parentElement!;
  const style = getComputedStyle(part);
  const cut = getComputedStyle(line).overflowY === 'hidden' && box.top >= line.getBoundingClientRect().bottom;
  // The middle stays where it is while a pressed control springs back.
  const place = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  return { ...place, opacity: cut || style.visibility === 'hidden' ? 0 : Number(style.opacity) };
}

const held = new WeakMap<HTMLElement, Animation>();

/**
 * One movement for parts that change their places all over a page. Called right before the change, it gives back what
 * is called right after it: every part glides from where it was seen to its new place. What goes fades out where it
 * stands and the others wait for that, what is new fades in once they have nearly arrived, so no two lie on each
 * other. It starts from what is on screen, so a change mid-way turns it around.
 */
export function holdPlaces(parts: HTMLElement[]): () => void {
  const before = parts.map(seenAt);
  return () => {
    for (const part of parts) {
      held.get(part)?.cancel();
      delete part.parentElement!.dataset.gliding;
    }
    if (reduced()) return;
    const after = parts.map(seenAt);
    const goes = before.some((from, index) => from.opacity && !after[index]!.opacity);
    const { duration, easing } = glideTiming('--t-move');
    const delay = goes ? 50 : 0;
    parts.forEach((part, index) => {
      const from = before[index]!;
      const to = after[index]!;
      const away = `${from.x - to.x}px ${from.y - to.y}px`;
      let motion: Animation;
      if (from.opacity && to.opacity) {
        if (away === '0px 0px' && from.opacity === to.opacity) return;
        motion = part.animate(
          [
            { translate: away, opacity: from.opacity },
            { translate: '0 0', opacity: to.opacity },
          ],
          { duration, easing, delay, fill: 'backwards' },
        );
      } else {
        if (from.opacity === to.opacity) return;
        const translate = to.opacity ? '0 0' : away;
        const [starts, ends] = to.opacity ? [0.3, 0.7] : [0, 0.18];
        motion = part.animate(
          [
            { translate, visibility: 'visible', opacity: from.opacity },
            { opacity: from.opacity, offset: starts },
            { opacity: to.opacity, offset: ends },
            { translate, visibility: 'visible', opacity: to.opacity },
          ],
          { duration: duration + delay },
        );
      }
      held.set(part, motion);
      const line = part.parentElement!;
      line.dataset.gliding = 'true';
      motion.onfinish = () => delete line.dataset.gliding;
    });
  };
}

const edges = new WeakMap<HTMLElement, () => void>();

/**
 * One movement for a box that opens or closes: its lower edge glides, and `below`, which stands under it, goes with it.
 * Called right before the change, it gives back what is called right after it. The box slides up behind its own top
 * while what it holds stays in place, so nothing is laid out on the way. It goes no further than the window shows, so
 * a long text opens as calmly as a short one. It starts from what is on screen, so a change mid-way turns it around.
 * The start of a box that closes comes back into view.
 */
export function holdEdge(box: HTMLElement, below: HTMLElement[]): (closes: boolean) => void {
  const inside = box.firstElementChild as HTMLElement;
  const edge = Math.min(box.getBoundingClientRect().bottom, innerHeight);
  const stood = inside.getBoundingClientRect().top;
  return (closes) => {
    edges.get(box)?.();
    if (closes) box.scrollIntoView({ block: 'nearest' });
    if (reduced()) return;
    const { top, height } = box.getBoundingClientRect();
    const from = edge - top;
    const to = Math.min(height, innerHeight - top);
    const tall = Math.max(from, to);
    // As tall as it is seen on the way, without moving what comes after it.
    Object.assign(box.style, { height: `${tall}px`, maxHeight: 'none', marginBottom: `${height - tall}px` });
    const timing: KeyframeAnimationOptions = { ...glideTiming('--t-size'), fill: 'both' };
    const move = (part: HTMLElement, start: number, end: number): Animation =>
      part.animate([{ translate: `0 ${start}px` }, { translate: `0 ${end}px` }], timing);
    const motions = [
      move(box, from - tall, to - tall),
      move(inside, tall - from, tall - to),
      ...below.map((part) => move(part, from - height, to - height)),
    ];
    // The page went back to the start of the box: what was seen inside is another part now.
    if (Math.abs(top - stood) > 1) motions.push(inside.animate({ opacity: [0, 1] }, timing));
    const settle = (): void => {
      edges.delete(box);
      Object.assign(box.style, { height: '', maxHeight: '', marginBottom: '' });
      for (const motion of motions) motion.cancel();
    };
    edges.set(box, settle);
    motions[0]!.onfinish = settle;
  };
}

const widths = new WeakMap<HTMLElement, { width: number; label: string; running?: Animation }>();

/**
 * Lets a control whose words change grow or shrink to them instead of snapping. Given as its `ref`. It starts
 * from the width last on screen, so a change that arrives mid-way carries on from there; small changes, such as
 * a figure ticking over, are left alone.
 */
export function settleWidth(control: HTMLElement | null): void {
  if (!control) return;
  const was = widths.get(control);
  // Mid-way, the width on screen is the animated one; at rest it is the one last laid out.
  const shown = was?.running ? control.offsetWidth : was?.width;
  was?.running?.cancel();
  const record: { width: number; label: string; running?: Animation } = {
    width: control.offsetWidth,
    label: control.textContent ?? '',
  };
  widths.set(control, record);
  if (!was || shown == null || Math.abs(shown - record.width) < 8 || reduced()) return;
  if (was.label === record.label && !was.running) return;
  record.running = control.animate([{ width: `${shown}px` }, { width: `${record.width}px` }], glideTiming('--t-move'));
  record.running.onfinish = () => {
    record.running = undefined;
  };
}
