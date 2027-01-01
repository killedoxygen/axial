import type { Coat } from '../scene';

export const coats = {
  rust: ['#4f2133', '#8a3632', '#bf5430', '#e67a3a', '#ffae63', '#fff1dc', '#c9b6bb'],
  ember: ['#3d1a2c', '#702a33', '#a54035', '#d9683c', '#ffa65e', '#ffe6c8', '#c79c92'],
  rose: ['#33203d', '#5c3350', '#8a4d5c', '#bd7565', '#f0b083', '#f2d5c4', '#b9929c'],
  plum: ['#2b2146', '#493260', '#70497a', '#a06a8c', '#d99c9c', '#e6c6b6', '#b78d9a'],
  basalt: ['#170f1f', '#2c2033', '#4a3a47', '#75595c', '#a98578', '#e0b892', '#9a7468'],
  sandstone: ['#5d2638', '#964032', '#cc6a35', '#f0994a', '#ffcf80', '#ffe7bd', '#cf9468'],
  dune: ['#5b3a3c', '#946049', '#c99058', '#ecbb76', '#ffe2a4', '#fff0cf', '#cfa680'],
  jade: ['#123642', '#1f5a5e', '#358074', '#6cb794', '#c5e6b0', '#eef0cc', '#9cbfa4'],
  moss: ['#1d2f35', '#36513f', '#5c7a46', '#93a957', '#d3d984', '#f2eec4', '#b0b184'],
  sea: ['#142c4c', '#254b76', '#3b739c', '#6fabc2', '#b9dfdc', '#eef3e6', '#a6c3cf'],
  bark: ['#2f1f30', '#50323f', '#794947', '#aa6c50', '#dfa26c', '#f5dcba', '#b78c78'],
  tawny: ['#3a2838', '#684148', '#986150', '#cb9060', '#f6ce8c', '#fff0d4', '#d2b09c'],
  stone: ['#2c2c44', '#4b4d66', '#747890', '#a6a8b4', '#ddd6cf', '#f2ebe0', '#b3aeb8'],
  frost: ['#4f6788', '#8099b6', '#b2c5d6', '#dfe8ed', '#fffaf0', '#ffffff', '#c4d0dc'],
} satisfies Record<string, Coat>;
