import assert from 'node:assert/strict';
import test from 'node:test';
import { toChildArray, type VNode } from 'preact';

import { Button } from '../src/ui/Atoms';
import { SelectionActionTray } from '../src/ui/SelectionActionTray';

type LooseVNode = VNode<Record<string, any>>;

function trayButtons(tray: VNode): LooseVNode[] {
  return toChildArray([(tray as LooseVNode).props.quiet?.props.children, tray.props.children]).filter(
    (child): child is LooseVNode => typeof child === 'object' && child !== null && child.type === Button,
  );
}

test('selection tray derives zero, one, many, select-all, clear, and actions from one required selection', () => {
  let clears = 0;
  let selects = 0;
  let actions = 0;
  const callbacks = {
    clear: () => {
      clears += 1;
    },
    selectAll: () => {
      selects += 1;
    },
  };

  assert.equal(
    SelectionActionTray({ selection: { selectedCount: 0, allSelected: false, ...callbacks }, actions: [] }),
    null,
  );

  const one = SelectionActionTray({
    selection: { selectedCount: 1, allSelected: true, ...callbacks },
    itemLabel: 'world',
    actions: [{ label: 'Delete', onClick: () => (actions += 1) }],
  });
  assert.ok(one);
  assert.equal(one.props.name, '1 selected world');
  const oneButtons = trayButtons(one);
  assert.deepEqual(
    oneButtons.map((button) => button.props.children),
    ['Clear', 'Delete'],
  );
  (oneButtons[0].props.onClick as () => void)();
  (oneButtons[1].props.onClick as () => void)();
  assert.deepEqual({ clears, actions }, { clears: 1, actions: 1 });

  const many = SelectionActionTray({
    selection: { selectedCount: 3, allSelected: false, ...callbacks },
    itemLabel: 'world',
    actions: [],
  });
  assert.ok(many);
  assert.equal(many.props.name, '3 selected worlds');
  const manyButtons = trayButtons(many);
  assert.deepEqual(
    manyButtons.map((button) => button.props.children),
    ['Select all', 'Clear'],
  );
  (manyButtons[0].props.onClick as () => void)();
  assert.equal(selects, 1);
});
