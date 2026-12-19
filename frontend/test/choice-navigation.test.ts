import assert from 'node:assert/strict';
import test from 'node:test';
import { createRef, toChildArray, type JSX } from 'preact';
import { loadSource } from './source';

const stubs = {
  'ui/use-choice-navigation': loadSource('ui/use-choice-navigation.ts', { 'preact/hooks': { useRef: createRef } }),
};
const { ChoicePills } = loadSource<typeof import('../src/ui/ChoicePills')>('ui/ChoicePills.tsx', stubs);
const { Segmented } = loadSource<typeof import('../src/ui/Segmented')>('ui/Segmented.tsx', {
  ...stubs,
  'ui/Icons': {},
  'ui/motion': {},
});
const { OptionTiles, ThemeTiles } = loadSource<typeof import('../src/ui/SettingsSheet')>('ui/SettingsSheet.tsx', {
  ...stubs,
  'ui/Atoms': { Chip: 'span' },
  'ui/Icons': {},
});

const choices = 'abcdef';
for (const mode of ['ChoicePills', 'OptionTiles', 'ThemeTiles', 'radiogroup', 'tablist'] as const) {
  const control = mode === 'tablist' || mode === 'radiogroup' ? `Segmented ${mode}` : mode;

  function render(value: string, unavailable = false) {
    const actions: string[] = [];
    const options = [...choices].map((value) => ({
      value,
      label: value,
      disabled: (unavailable && mode !== 'ChoicePills' && mode !== 'OptionTiles') || 'acf'.includes(value),
    }));
    const props = { value, options, ariaLabel: 'Choices', onChange: (next: string) => actions.push(`select ${next}`) };
    let group: JSX.Element;
    if (mode === 'ChoicePills') group = ChoicePills({ ...props, disabled: unavailable });
    else if (mode === 'OptionTiles') group = OptionTiles({ ...props, disabled: unavailable });
    else if (mode === 'ThemeTiles') {
      group = ThemeTiles({
        ...props,
        options: options.map(({ value, label, disabled }) => ({
          value,
          label,
          disabledReason: disabled ? 'Locked' : undefined,
        })),
      });
    } else group = Segmented({ ...props, role: mode });
    const buttons = toChildArray(group.props.children)
      .filter((child): child is JSX.Element => typeof child === 'object' && child !== null && child.type === 'button')
      .map((button) => button.props);
    assert.ok(group.ref && typeof group.ref === 'object');
    group.ref.current = {
      querySelectorAll(selector: string) {
        assert.equal(selector, 'button');
        return buttons.map((_, i) => ({ focus: () => actions.push(`focus ${options[i].value}`) }));
      },
    };
    function press(index: number, key: string) {
      const event = Object.assign(new Event('keydown', { cancelable: true }), { key });
      buttons[index].onKeyDown(event);
      return event.defaultPrevented;
    }
    return { buttons, actions, press, role: group.props.role, tabStops: buttons.map((button) => button.tabIndex) };
  }

  test(`${control} keeps the disabled selection and tabs to the first enabled choice`, () => {
    const { buttons, role, tabStops } = render('c');
    assert.equal(role, mode === 'tablist' ? 'tablist' : 'radiogroup');
    assert.equal(buttons[2].role, mode === 'tablist' ? 'tab' : 'radio');
    assert.equal(buttons[2][mode === 'tablist' ? 'aria-selected' : 'aria-checked'], true);
    assert.deepEqual(tabStops, [-1, 0, -1, -1, -1, -1]);
    assert.deepEqual(render('missing').tabStops, tabStops);
    assert.deepEqual(render('d').tabStops, [-1, -1, -1, 0, -1, -1]);
  });

  test(`${control} skips disabled choices, wraps and focuses before changing selection`, () => {
    for (const [from, key, to] of [
      ['b', 'ArrowRight', 'd'],
      ['d', 'ArrowLeft', 'b'],
      ['e', 'ArrowDown', 'b'],
      ['b', 'ArrowUp', 'e'],
      ['d', 'Home', 'b'],
      ['d', 'End', 'e'],
    ]) {
      const { press, actions } = render(from);
      assert.equal(press(choices.indexOf(from), key), true);
      assert.deepEqual(actions, [`focus ${to}`, `select ${to}`], key);
    }
    const { press, actions } = render('b');
    assert.equal(press(1, 'Tab'), false);
    assert.equal(press(1, 'Home'), true);
    assert.deepEqual(actions, ['focus b']);
  });

  test(`${control} has no tab stop or changes when unavailable`, () => {
    const { buttons, actions, press, tabStops } = render('d', true);
    assert.ok(buttons.every((button) => button.disabled));
    assert.deepEqual(tabStops, [-1, -1, -1, -1, -1, -1]);
    press(3, 'End');
    buttons[1].onClick();
    assert.deepEqual(actions, []);
  });

  test(`${control} only selects a new enabled choice on click`, () => {
    const { buttons, actions } = render('d');
    buttons[2].onClick();
    buttons[3].onClick();
    buttons[4].onClick();
    assert.deepEqual(actions, ['select e']);
  });
}
