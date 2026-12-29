import type { ThreeModule } from './skin-three-loader';
import type { SkinVariant } from '../generated/SkinVariant';

interface Region {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface FaceRegions {
  px: Region;
  nx: Region;
  py: Region;
  ny: Region;
  pz: Region;
  nz: Region;
}

export interface SkinModelParts {
  head: import('three').Group;
  rightArm: import('three').Group;
  leftArm: import('three').Group;
  rightLeg: import('three').Group;
  leftLeg: import('three').Group;
  /** Hangs from the shoulders. */
  cape: import('three').Group | null;
}

export interface SkinModelBounds {
  centerY: number;
  halfWidth: number;
  halfHeight: number;
}

/** How far a figure is turned from looking straight ahead, so that one of its sides is seen. */
export const FIGURE_YAW = 0.3;

const CAPE_WIDTH = 10;
const CAPE_HEIGHT = 16;
const CAPE_DEPTH = 1;
const CAPE_PIVOT_Y = 24;
const CAPE_PIVOT_Z = -2.65;

/**
 * How a figure stands. With nothing given as in its picture; alive it holds its arms a little further `out` or `forth`,
 * and its cape further `off` its back.
 */
export function stand(parts: SkinModelParts, { out = 0, forth = 0, off = 0 } = {}): void {
  parts.rightArm.rotation.set(0.1 + forth, 0, -0.03 - out);
  parts.leftArm.rotation.set(-0.1 - forth, 0, 0.03 + out);
  parts.rightLeg.rotation.x = -0.06;
  parts.leftLeg.rotation.x = 0.06;
  if (parts.cape) parts.cape.rotation.x = 0.12 + off;
}

function region(x: number, y: number, w: number, h: number): Region {
  return { x, y, w, h };
}

function headFaces(overlay: boolean): FaceRegions {
  const ox = overlay ? 32 : 0;
  return {
    px: region(ox + 16, 8, 8, 8),
    nx: region(ox, 8, 8, 8),
    py: region(ox + 8, 0, 8, 8),
    ny: region(ox + 16, 0, 8, 8),
    pz: region(ox + 8, 8, 8, 8),
    nz: region(ox + 24, 8, 8, 8),
  };
}

function bodyFaces(overlay: boolean): FaceRegions {
  const y = overlay ? 36 : 20;
  const topY = overlay ? 32 : 16;
  return {
    px: region(28, y, 4, 12),
    nx: region(16, y, 4, 12),
    py: region(20, topY, 8, 4),
    ny: region(28, topY, 8, 4),
    pz: region(20, y, 8, 12),
    nz: region(32, y, 8, 12),
  };
}

function armFaces(frontX: number, rowX: number, topY: number, armWidth: number): FaceRegions {
  const rowY = topY + 4;
  return {
    px: region(frontX + armWidth, rowY, 4, 12),
    nx: region(rowX, rowY, 4, 12),
    py: region(frontX, topY, armWidth, 4),
    ny: region(frontX + armWidth, topY, armWidth, 4),
    pz: region(frontX, rowY, armWidth, 12),
    nz: region(frontX + armWidth + 4, rowY, armWidth, 12),
  };
}

function legFaces(frontX: number, rowX: number, topY: number): FaceRegions {
  const rowY = topY + 4;
  return {
    px: region(frontX + 4, rowY, 4, 12),
    nx: region(rowX, rowY, 4, 12),
    py: region(frontX, topY, 4, 4),
    ny: region(frontX + 4, topY, 4, 4),
    pz: region(frontX, rowY, 4, 12),
    nz: region(frontX + 8, rowY, 4, 12),
  };
}

function capeRegion(image: { width: number; height: number }, x: number, y: number, w: number, h: number): Region {
  const scale = image.width >= 64 && image.height >= 32 ? image.width / 64 : 1;
  return region(
    Math.round(x * scale),
    Math.round(y * scale),
    Math.max(1, Math.round(w * scale)),
    Math.max(1, Math.round(h * scale)),
  );
}

function capeFaces(image: { width: number; height: number }): FaceRegions {
  return {
    px: capeRegion(image, 11, 1, 1, 16),
    nx: capeRegion(image, 0, 1, 1, 16),
    py: capeRegion(image, 1, 0, 10, 1),
    ny: capeRegion(image, 11, 0, 10, 1),
    pz: capeRegion(image, 12, 1, 10, 16),
    nz: capeRegion(image, 1, 1, 10, 16),
  };
}

/** A pixel on a face's edge may ask for a colour just past it, where the picture goes on with another face. */
function stayInFace(shader: { vertexShader: string; fragmentShader: string }): void {
  shader.vertexShader = `attribute vec4 face;\nvarying vec4 vFace;\n${shader.vertexShader.replace(
    '#include <uv_vertex>',
    '#include <uv_vertex>\nvFace = face;',
  )}`;
  shader.fragmentShader = `varying vec4 vFace;\n${shader.fragmentShader.replace(
    '#include <map_fragment>',
    'diffuseColor *= texture2D(map, clamp(vMapUv, vFace.xy, vFace.zw));',
  )}`;
}

/** What a figure's boxes are covered with, which may have `holes`. Every face shows its own region of the picture. */
function clothOf(THREE: ThreeModule, holes: boolean): Cloth {
  const cloth = new THREE.MeshLambertMaterial({
    transparent: holes,
    alphaTest: holes ? 0.1 : 0,
    emissive: new THREE.Color(0x101010),
    emissiveIntensity: 0.16,
  });
  cloth.onBeforeCompile = stayInFace;
  return cloth;
}

/** Takes the picture over and closes it. */
function textureOf(THREE: ThreeModule, image: ImageBitmap): import('three').CanvasTexture {
  const canvas = document.createElement('canvas');
  canvas.width = image.width;
  canvas.height = image.height;
  canvas.getContext('2d')!.drawImage(image, 0, 0);
  image.close();
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  texture.magFilter = THREE.NearestFilter;
  texture.minFilter = THREE.NearestFilter;
  texture.generateMipmaps = false;
  return texture;
}

type Cloth = import('three').MeshLambertMaterial;
type Triple = [number, number, number];

function boxOf(
  THREE: ThreeModule,
  cloth: Cloth,
  { px, nx, py, ny, pz, nz }: FaceRegions,
  size: Triple,
  position: Triple,
): import('three').Mesh {
  const { width, height } = cloth.map!.image as HTMLCanvasElement;
  const geometry = new THREE.BoxGeometry(...size);
  const uv = geometry.getAttribute('uv');
  const face = new THREE.BufferAttribute(new Float32Array(uv.count * 4), 4);
  // Four corners to a side, the sides in this order.
  [px, nx, py, ny, pz, nz].forEach(({ x, y, w, h }, side) => {
    for (let corner = side * 4; corner < side * 4 + 4; corner += 1) {
      uv.setXY(corner, (x + uv.getX(corner) * w) / width, 1 - (y + (1 - uv.getY(corner)) * h) / height);
      face.setXYZW(
        corner,
        (x + 0.5) / width,
        1 - (y + h - 0.5) / height,
        (x + w - 0.5) / width,
        1 - (y + 0.5) / height,
      );
    }
  });
  geometry.setAttribute('face', face);
  const mesh = new THREE.Mesh(geometry, cloth);
  mesh.position.set(...position);
  return mesh;
}

function shadowOf(THREE: ThreeModule): import('three').Mesh {
  const canvas = document.createElement('canvas');
  canvas.width = 256;
  canvas.height = 256;
  const ctx = canvas.getContext('2d')!;
  const shadow = ctx.createRadialGradient(128, 128, 6, 128, 128, 112);
  shadow.addColorStop(0, 'rgba(0, 0, 0, 0.34)');
  shadow.addColorStop(0.55, 'rgba(0, 0, 0, 0.16)');
  shadow.addColorStop(1, 'rgba(0, 0, 0, 0)');
  ctx.fillStyle = shadow;
  ctx.fillRect(0, 0, canvas.width, canvas.height);

  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  const mesh = new THREE.Mesh(
    new THREE.PlaneGeometry(24, 13),
    new THREE.MeshBasicMaterial({ map: texture, transparent: true, depthWrite: false, side: THREE.DoubleSide }),
  );
  mesh.position.set(0, -0.25, 0);
  mesh.rotation.x = -Math.PI / 2;
  return mesh;
}

/** The figure itself, with its feet on the floor, in cloths that get their pictures here. */
function modelOf(
  THREE: ThreeModule,
  cloths: { skin: Cloth; over: Cloth; cape: Cloth },
  { skin, cape, variant }: SkinLook,
): { body: import('three').Group; parts: SkinModelParts; dispose: () => void } {
  const armWidth = variant === 'slim' ? 3 : 4;
  const armX = 4 + armWidth / 2;
  const pictures = [textureOf(THREE, skin)];
  cloths.skin.map = cloths.over.map = pictures[0]!;
  const body = new THREE.Group();
  const pivot = (x: number, y: number, z = 0): import('three').Group => {
    const made = new THREE.Group();
    made.position.set(x, y, z);
    body.add(made);
    return made;
  };
  const head = pivot(0, 24);
  head.rotation.order = 'YXZ';
  const rightArm = pivot(-armX, 22);
  const leftArm = pivot(armX, 22);
  const rightLeg = pivot(-2, 12);
  const leftLeg = pivot(2, 12);

  const boxes: Array<import('three').Mesh> = [];
  const cover = (part: import('three').Group, box: import('three').Mesh): void => {
    part.add(box);
    boxes.push(box);
  };
  /** A part of the body, and what is worn over it, which stands off by `room` in all. */
  const dress = (part: import('three').Group, own: FaceRegions, over: FaceRegions, at: Triple, room: number): void => {
    const size: Triple = [own.pz.w, own.pz.h, own.px.w];
    const box = boxOf(THREE, cloths.skin, own, size, at);
    // Where two parts touch the later one shows, from whichever side the figure is seen.
    box.renderOrder = boxes.length;
    cover(part, box);
    cover(part, boxOf(THREE, cloths.over, over, size.map((side) => side + room) as Triple, at));
  };
  const arm = (frontX: number, rowX: number, topY: number): FaceRegions => armFaces(frontX, rowX, topY, armWidth);
  dress(head, headFaces(false), headFaces(true), [0, 4, 0], 0.7);
  dress(body, bodyFaces(false), bodyFaces(true), [0, 18, 0], 0.55);
  dress(rightArm, arm(44, 40, 16), arm(44, 40, 32), [0, -4, 0], 0.5);
  dress(leftArm, arm(36, 32, 48), arm(52, 48, 48), [0, -4, 0], 0.5);
  dress(rightLeg, legFaces(4, 0, 16), legFaces(4, 0, 32), [0, -6, 0], 0.5);
  dress(leftLeg, legFaces(20, 16, 48), legFaces(4, 0, 48), [0, -6, 0], 0.5);

  let hanging: import('three').Group | null = null;
  if (cape) {
    const picture = textureOf(THREE, cape);
    pictures.push(picture);
    cloths.cape.map = picture;
    hanging = pivot(0, CAPE_PIVOT_Y, CAPE_PIVOT_Z);
    const size: Triple = [CAPE_WIDTH, CAPE_HEIGHT, CAPE_DEPTH];
    const at: Triple = [0, -CAPE_HEIGHT / 2, -CAPE_DEPTH / 2];
    cover(hanging, boxOf(THREE, cloths.cape, capeFaces(picture.image as HTMLCanvasElement), size, at));
  }

  const parts = { head, rightArm, leftArm, rightLeg, leftLeg, cape: hanging };
  stand(parts);
  return {
    body,
    parts,
    dispose: () => {
      for (const box of boxes) box.geometry.dispose();
      for (const picture of pictures) picture.dispose();
    },
  };
}

/** What a figure wears. */
export interface SkinLook {
  skin: ImageBitmap;
  cape: ImageBitmap | null;
  variant: SkinVariant;
}

export interface FigureScene {
  scene: import('three').Scene;
  /** Turned with whatever it wears. */
  figure: import('three').Group;
  /** Puts something else on, and closes its pictures. */
  wear: (look: SkinLook) => SkinModelParts;
  dispose: () => void;
}

/** A figure in its light, over its shadow. It can change what it wears; all that takes long to set up stays. */
export function figureScene(THREE: ThreeModule): FigureScene {
  const scene = new THREE.Scene();
  const key = new THREE.DirectionalLight(0xffffff, 1.45);
  const fill = new THREE.DirectionalLight(0xffffff, 0.32);
  key.position.set(-28, 48, 36);
  fill.position.set(30, 22, -28);
  const shadow = shadowOf(THREE);
  const figure = new THREE.Group();
  figure.rotation.y = FIGURE_YAW;
  scene.add(new THREE.AmbientLight(0xffffff, 1.12), key, fill, shadow, figure);

  const cloths = { skin: clothOf(THREE, false), over: clothOf(THREE, true), cape: clothOf(THREE, true) };
  let worn: ReturnType<typeof modelOf> | null = null;
  return {
    scene,
    figure,
    wear: (look) => {
      worn?.dispose();
      worn = modelOf(THREE, cloths, look);
      figure.clear().add(worn.body);
      return worn.parts;
    },
    dispose: () => {
      worn?.dispose();
      for (const cloth of Object.values(cloths)) cloth.dispose();
      const material = shadow.material as import('three').MeshBasicMaterial;
      material.map?.dispose();
      material.dispose();
      shadow.geometry.dispose();
    },
  };
}

export function modelBounds(variant: SkinVariant): SkinModelBounds {
  const armWidth = variant === 'slim' ? 3 : 4;
  const modelWidth = 8 + 2 * armWidth + 0.55;
  const modelDepth = 8.7;
  const modelHeight = 32.7;
  return {
    centerY: modelHeight / 2,
    halfWidth: Math.sqrt((modelWidth / 2) ** 2 + (modelDepth / 2) ** 2),
    halfHeight: modelHeight / 2,
  };
}
