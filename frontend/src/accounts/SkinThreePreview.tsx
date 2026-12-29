import type { JSX } from 'preact';
import { onGameplayIdle, presentationPaused } from '../ui/use-now';
import { useEffect, useRef, useState } from 'preact/hooks';
import {
  addFloorSpotlight,
  addSceneLighting,
  buildSkinModel,
  FIGURE_YAW,
  modelBounds,
  stand,
  type SkinModelBounds,
  type SkinModelParts,
} from './skin-model';
import { loadThree, type ThreeModule } from './skin-three-loader';
import { loadOptionalBitmap, loadSkinBitmap } from './skin-textures';
import type { SkinVariant } from '../generated/SkinVariant';

/** Seconds until a figure has turned to its other side, until it looks where it means to, and until it is at rest. */
const TURN_S = 0.75;
const LOOK_S = 0.6;
const REST_S = 0.3;
/** It loses interest in a pointer that has rested this long. */
const BORED_MS = 5000;
const FIT_FOV_DEGREES = 34;
const FIT_ZOOM = 0.96;
const OVERLAY_MODEL_GAP_PX = 14;
const NAMETAG_HEIGHT_PX = 26;

export interface SkinThreeFitPadding {
  top?: number;
  bottom?: number;
  side?: number;
}

export interface SkinThreePreviewProps {
  src: string;
  capeSrc?: string;
  name: string;
  nametag?: string | null;
  variant: SkinVariant;
  showOuterLayers: boolean;
  fitPadding?: SkinThreeFitPadding;
  /** Shows its back, where the cape hangs. */
  turned?: boolean;
  /** It comes to rest, to stand as it does in its picture. */
  resting?: boolean;
  /** A skin has been put on and drawn. */
  onWorn?: (src: string) => void;
}

interface SceneHandle {
  setLook: (look: SkinLook) => Promise<void>;
  /** Draws once, for a change made while nothing moves. */
  refresh: () => void;
  dispose: () => void;
}

interface SkinThreeFitMetrics {
  overlayTopPx: number;
}

function fitCameraToCanvas({
  THREE,
  camera,
  canvas,
  bounds,
  overlayHeightPx,
  fitPadding,
}: {
  THREE: ThreeModule;
  camera: import('three').PerspectiveCamera;
  canvas: HTMLCanvasElement;
  bounds: SkinModelBounds;
  overlayHeightPx: number;
  fitPadding?: SkinThreeFitPadding;
}): SkinThreeFitMetrics {
  const width = Math.max(1, Math.round(canvas.getBoundingClientRect().width));
  const height = Math.max(1, Math.round(canvas.getBoundingClientRect().height));
  const aspect = width / height;
  const hasOverlay = overlayHeightPx > 0;
  const topPadding = fitPadding?.top ?? (hasOverlay ? 0.2 : 0.12);
  const bottomPadding = fitPadding?.bottom ?? 0.18;
  const sidePadding = fitPadding?.side ?? 0.12;
  const usableWidth = Math.max(width * (1 - sidePadding * 2), 1);
  const usableHeight = Math.max(height * (1 - topPadding - bottomPadding), 1);
  const verticalFov = THREE.MathUtils.degToRad(FIT_FOV_DEGREES);
  const horizontalFov = 2 * Math.atan(Math.tan(verticalFov / 2) * aspect);
  const paddedHalfHeight = bounds.halfHeight * (height / usableHeight);
  const paddedHalfWidth = bounds.halfWidth * (width / usableWidth);
  const distance =
    Math.max(paddedHalfHeight / Math.tan(verticalFov / 2), paddedHalfWidth / Math.tan(horizontalFov / 2)) / FIT_ZOOM;
  const visibleHalfHeight = distance * Math.tan(verticalFov / 2);
  const targetY = bounds.centerY - (bottomPadding - topPadding) * visibleHalfHeight;

  camera.fov = FIT_FOV_DEGREES;
  camera.aspect = aspect;
  camera.position.set(0, targetY, distance);
  camera.lookAt(0, targetY, 0);
  camera.updateProjectionMatrix();

  const projectY = (worldY: number): number => {
    const normalized = (worldY - targetY) / distance / Math.max(Math.tan(verticalFov / 2), 0.001);
    return THREE.MathUtils.clamp(((1 - normalized) / 2) * height, 0, height);
  };
  const modelTop = projectY(bounds.centerY + bounds.halfHeight);

  return {
    overlayTopPx: Math.round(
      THREE.MathUtils.clamp(modelTop - overlayHeightPx - OVERLAY_MODEL_GAP_PX, 8, Math.max(8, height * 0.18)),
    ),
  };
}

/** What a figure wears; the rest of the scene outlives it. */
interface SkinLook {
  src: string;
  capeSrc?: string;
  variant: SkinVariant;
}

interface LoadedLook {
  skin: ImageBitmap;
  cape: ImageBitmap | null;
  variant: SkinVariant;
}

function lookKey(look: SkinLook): string {
  return `${look.src}|${look.capeSrc ?? ''}|${look.variant}`;
}

async function loadLook(look: SkinLook): Promise<LoadedLook> {
  const [skin, cape] = await Promise.all([loadSkinBitmap(look.src), loadOptionalBitmap(look.capeSrc, 'cape')]);
  return { skin, cape, variant: look.variant };
}

/** Follows a goal as something with weight does: it sets off gently and comes to rest without passing it. */
function follower(value: number) {
  let speed = 0;
  return {
    value: () => value,
    speed: () => speed,
    follow: (goal: number, seconds: number, passed: number) => {
      const pull = 4.7 / seconds;
      const left = Math.exp(-pull * passed);
      const push = (speed + pull * (value - goal)) * passed;
      value = goal + (value - goal + push) * left;
      speed = (speed - pull * push) * left;
    },
    put: (at: number) => {
      value = at;
      speed = 0;
    },
  };
}

const between = (value: number, most: number): number => Math.max(-most, Math.min(most, value));

async function setupScene(
  canvas: HTMLCanvasElement,
  props: () => SkinThreePreviewProps,
  setFitMetrics: (metrics: SkinThreeFitMetrics) => void,
  setError: (error: boolean) => void,
): Promise<SceneHandle> {
  const first = props();
  const THREE = await loadThree();
  const disposables: Array<() => void> = [];
  const firstLook = await loadLook(first);
  let renderer: import('three').WebGLRenderer;
  try {
    renderer = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true, preserveDrawingBuffer: true });
  } catch (error) {
    firstLook.skin.close();
    firstLook.cape?.close();
    throw error;
  }
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
  // Asking each new material's shader for errors makes the page wait for it.
  renderer.debug.checkShaderErrors = false;

  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(FIT_FOV_DEGREES, 1, 0.1, 500);
  addSceneLighting(THREE, scene, disposables);
  addFloorSpotlight(THREE, scene, disposables);

  const group = new THREE.Group();
  group.rotation.y = FIGURE_YAW;
  scene.add(group);

  // The figure itself: rebuilt in place when the look changes, so the scene, its motion and the canvas stay.
  let worn: { key: string; parts: SkinModelParts; release: () => void } | null = null;
  let bounds: SkinModelBounds = modelBounds({ variant: first.variant, showOuterLayers: first.showOuterLayers });
  const wear = (key: string, look: LoadedLook): void => {
    const body = new THREE.Group();
    group.add(body);
    const owned: Array<() => void> = [() => group.remove(body)];
    const parts = buildSkinModel({
      THREE,
      group: body,
      skinBitmap: look.skin,
      capeBitmap: look.cape,
      variant: look.variant,
      showOuterLayers: first.showOuterLayers,
      disposables: owned,
    });
    worn?.release();
    worn = {
      key,
      parts,
      release: () => {
        owned.forEach((dispose) => dispose());
        look.skin.close();
        look.cape?.close();
      },
    };
    bounds = modelBounds({ variant: look.variant, showOuterLayers: first.showOuterLayers });
  };
  wear(lookKey(first), firstLook);

  let frame = 0;
  let paused = true;
  let canvasVisible = true;
  // Where the figure looks: at the pointer, as the one in the game's inventory does.
  let look: { yaw: number; pitch: number; at: number } | null = null;
  // How far it has been turned by hand.
  let turnedBy = 0;
  let drag: { from: number; at: number } | null = null;
  const yaw = follower(FIGURE_YAW);
  const headYaw = follower(0);
  const headPitch = follower(0);
  const capeSwing = follower(0);
  const breath = follower(0);
  let backShown = false;
  let breathing = 0;
  let drawnAt = performance.now();
  const reset = (): void => {
    turnedBy = 0;
    yaw.put(FIGURE_YAW);
    for (const part of [headYaw, headPitch, capeSwing, breath]) part.put(0);
  };

  function resize(): void {
    const width = Math.max(1, canvas.clientWidth);
    const height = Math.max(1, canvas.clientHeight);
    renderer.setSize(width, height, false);
    const current = props();
    setFitMetrics(
      fitCameraToCanvas({
        THREE,
        camera,
        canvas,
        bounds,
        overlayHeightPx: current.nametag ? NAMETAG_HEIGHT_PX : 0,
        fitPadding: current.fitPadding,
      }),
    );
    // A resize clears the canvas; draw now so no frame goes blank, even while the loop is paused.
    draw();
  }

  const instant = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  function draw(time = performance.now()): void {
    const { parts } = worn!;
    const { turned = false, resting = false } = props();
    const passed = Math.min(0.25, Math.max(0, time - drawnAt) / 1000);
    drawnAt = time;
    if (backShown !== turned || resting) {
      backShown = turned;
      turnedBy = Math.round(turnedBy / (2 * Math.PI)) * 2 * Math.PI;
    }
    const facing = FIGURE_YAW + turnedBy + (turned ? Math.PI - 2 * FIGURE_YAW : 0);
    if (paused) {
      yaw.put(facing);
    } else {
      const seen = look && !drag && !turned && !resting && time - look.at < BORED_MS ? look : null;
      // Turned away by hand it looks straight ahead again.
      const front = Math.max(0, Math.cos(turnedBy));
      const body = facing + (seen ? (seen.yaw - FIGURE_YAW) * 0.3 * front : 0);
      yaw.follow(body, resting ? REST_S : drag ? 0.12 : turned ? TURN_S : LOOK_S, passed);
      headYaw.follow(seen ? between(seen.yaw - body, 0.6) * front : 0, resting ? REST_S : LOOK_S, passed);
      headPitch.follow(seen ? seen.pitch * front : 0, resting ? REST_S : LOOK_S, passed);
      capeSwing.follow(resting ? 0 : Math.min(0.4, Math.abs(yaw.speed()) * 0.07), resting ? REST_S : 0.5, passed);
      breath.follow(resting ? 0 : 1, resting ? REST_S : 2, passed);
      breathing += passed;
    }
    group.rotation.y = yaw.value();
    parts.head.rotation.y = headYaw.value();
    parts.head.rotation.x = headPitch.value();
    const deep = breath.value();
    stand(parts, {
      out: deep * 0.03 * (1 - Math.cos(breathing * 1.7)),
      forth: deep * 0.035 * Math.sin(breathing * 1.2),
      off: capeSwing.value() + deep * 0.015 * (1 - Math.cos(breathing * 1.2)),
    });
    renderer.render(scene, camera);
  }

  function render(time: number): void {
    draw(time);
    frame = window.requestAnimationFrame(render);
  }

  function syncPaused(): void {
    const next = instant || presentationPaused() || !canvasVisible;
    if (paused === next) return;
    paused = next;
    if (paused) {
      if (frame !== 0) window.cancelAnimationFrame(frame);
      frame = 0;
    } else if (frame === 0) {
      frame = window.requestAnimationFrame(render);
    }
  }
  const onVisibilityChange = (): void => syncPaused();
  const intersectionObserver = new IntersectionObserver((entries) => {
    canvasVisible = entries[entries.length - 1]?.isIntersecting ?? true;
    syncPaused();
  });
  intersectionObserver.observe(canvas);
  const unsubscribe = onGameplayIdle(syncPaused);
  document.addEventListener('visibilitychange', onVisibilityChange);

  const resizeObserver = new ResizeObserver(resize);
  resizeObserver.observe(canvas);
  resize();
  syncPaused();

  const onPointerDown = (event: PointerEvent): void => {
    drag = { from: turnedBy, at: event.clientX };
    canvas.setPointerCapture(event.pointerId);
  };
  const onPointerMove = (event: PointerEvent): void => {
    if (!drag) return;
    turnedBy = drag.from + (event.clientX - drag.at) / 90;
    if (paused) draw();
  };
  const onPointerUp = (): void => {
    // Let go, it turns on a little.
    if (drag && !paused) turnedBy += yaw.speed() * 0.15;
    drag = null;
  };
  const onLook = (event: PointerEvent): void => {
    const box = canvas.getBoundingClientRect();
    const reach = box.height * 0.8;
    look = {
      yaw: between(Math.atan2(event.clientX - box.left - box.width / 2, reach), 0.85),
      pitch: between(Math.atan2(event.clientY - box.top - box.height * 0.3, reach * 1.6), 0.28),
      at: performance.now(),
    };
  };
  const onLookAway = (): void => {
    look = null;
  };

  canvas.addEventListener('pointerdown', onPointerDown);
  canvas.addEventListener('pointermove', onPointerMove);
  canvas.addEventListener('pointerup', onPointerUp);
  canvas.addEventListener('pointercancel', onPointerUp);
  window.addEventListener('pointermove', onLook, { passive: true });
  document.documentElement.addEventListener('pointerleave', onLookAway);

  let disposed = false;
  let wanted = 0;
  return {
    refresh: () => {
      if (paused) draw();
    },
    // Keep the current skin visible until the most recent request has finished loading.
    setLook: async (look) => {
      const key = lookKey(look);
      const ticket = ++wanted;
      if (key === worn?.key) {
        setError(false);
        props().onWorn?.(look.src);
        return;
      }
      let loaded: LoadedLook;
      try {
        loaded = await loadLook(look);
      } catch {
        if (ticket === wanted && !disposed) setError(true);
        return;
      }
      if (ticket !== wanted || disposed) {
        loaded.skin.close();
        loaded.cape?.close();
        return;
      }
      wear(key, loaded);
      setError(false);
      if (props().resting) reset();
      resize();
      props().onWorn?.(look.src);
    },
    dispose: () => {
      disposed = true;
      window.cancelAnimationFrame(frame);
      resizeObserver.disconnect();
      intersectionObserver.disconnect();
      unsubscribe();
      document.removeEventListener('visibilitychange', onVisibilityChange);
      canvas.removeEventListener('pointerdown', onPointerDown);
      canvas.removeEventListener('pointermove', onPointerMove);
      canvas.removeEventListener('pointerup', onPointerUp);
      canvas.removeEventListener('pointercancel', onPointerUp);
      window.removeEventListener('pointermove', onLook);
      document.documentElement.removeEventListener('pointerleave', onLookAway);
      worn?.release();
      disposables.forEach((dispose) => dispose());
      renderer.dispose();
    },
  };
}

export function SkinThreePreview(props: SkinThreePreviewProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState(false);
  const [fitMetrics, setFitMetrics] = useState<SkinThreeFitMetrics>({ overlayTopPx: 10 });
  const handleRef = useRef<SceneHandle | null>(null);
  const propsRef = useRef(props);
  propsRef.current = props;
  // One scene for the component's life; a new look is put on in it.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return undefined;
    let active = true;
    setReady(false);
    setError(false);
    const guard =
      <T,>(set: (value: T) => void) =>
      (value: T): void => {
        if (active) set(value);
      };

    void setupScene(canvas, () => propsRef.current, guard(setFitMetrics), guard(setError))
      .then((handle) => {
        if (!active) {
          handle.dispose();
          return;
        }
        handleRef.current = handle;
        void handle.setLook(propsRef.current);
        setReady(true);
      })
      .catch(() => {
        if (active) setError(true);
      });

    return () => {
      active = false;
      handleRef.current?.dispose();
      handleRef.current = null;
    };
  }, [props.showOuterLayers]);

  useEffect(() => {
    void handleRef.current?.setLook(props);
  }, [props.src, props.capeSrc, props.variant]);

  useEffect(() => handleRef.current?.refresh(), [props.turned]);

  return (
    <div
      class="cp-skin-three"
      data-skin-three-preview={error ? 'error' : ready ? 'ready' : 'loading'}
      aria-label={`${props.name} 3D skin preview`}
      style={
        {
          '--skin-three-overlay-top': `${fitMetrics.overlayTopPx}px`,
        } as JSX.CSSProperties
      }
    >
      <canvas ref={canvasRef} aria-hidden="true" />
      {error && <div class="cp-skin-three__status">3D preview unavailable</div>}
      {props.nametag && (
        <div class="cp-skin-three__overlays">
          <div class="cp-skin-nametag" title="Active player" aria-label={`Active player: ${props.nametag}`}>
            <span>{props.nametag}</span>
          </div>
        </div>
      )}
    </div>
  );
}
