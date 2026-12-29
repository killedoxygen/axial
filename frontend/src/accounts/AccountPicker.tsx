import type { JSX } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { accountsSnapshot, selectAccount } from './state';
import { openContextMenu } from '../ui/ContextMenu';
import { Icon } from '../ui/Icons';
import { glideThumb, settleChildren } from '../ui/motion';
import { Popover } from '../ui/Popover';
import { tipProps } from '../ui/Tip';
import { AccountHead, AccountKindChip, AccountKindMark, accountName } from './account-face';
import { AccountAdders, AccountList, accountMenuItems, accountSwitch } from './account-rows';

/**
 * The accounts as the page's tabs, then the way to add one. The tab of the one being played as opens what can be done
 * with it. Always one line: names while they fit; when they do not, the others show their heads alone, named in a
 * tooltip; when that does not fit either, the rest go behind "+N", which opens them as a list.
 */
export function AccountPicker(): JSX.Element {
  const snapshot = accountsSnapshot.value;
  const accounts = snapshot.accounts;

  const rowRef = useRef<HTMLDivElement | null>(null);
  const moreRef = useRef<HTMLButtonElement>(null);
  const addRef = useRef<HTMLButtonElement>(null);
  const [layout, setLayout] = useState({ compact: false, hidden: 0 });
  const [open, setOpen] = useState<'more' | 'add' | null>(null);
  const close = (): void => setOpen(null);
  const toggle = (kind: 'more' | 'add'): void => setOpen(open === kind ? null : kind);

  // The last `hidden` accounts that are not the active one sit behind "+N".
  const idle = accounts.filter((account) => !account.active);
  const behind = new Set(idle.slice(idle.length - layout.hidden));

  const key = accounts.map((account) => `${account.account_id}:${accountName(account)}:${account.active}`).join('|');
  useLayoutEffect(() => {
    const row = rowRef.current!;
    // Tried on the live row before it paints: every name, then heads, then one head fewer until it fits.
    const arrange = (): void => {
      const others = [...row.querySelectorAll<HTMLElement>('[role="tab"]:not([data-active="true"])')];
      const more = row.querySelector<HTMLElement>('[data-more]')!;
      const fits = (compact: boolean, hidden: number): boolean => {
        row.toggleAttribute('data-compact', compact);
        others.forEach((account, index) => {
          account.hidden = index >= others.length - hidden;
        });
        more.hidden = hidden === 0;
        // By the last one's place: the row's own width counts tabs that are still gliding.
        const last = addRef.current!;
        return last.offsetLeft + last.offsetWidth <= row.clientWidth;
      };
      let next = { compact: false, hidden: 0 };
      if (!fits(false, 0)) {
        next = { compact: true, hidden: 0 };
        while (!fits(true, next.hidden) && next.hidden < others.length)
          next = { compact: true, hidden: next.hidden + 1 };
      }
      setLayout((current) => (current.compact === next.compact && current.hidden === next.hidden ? current : next));
    };
    arrange();
    const observer = new ResizeObserver(arrange);
    observer.observe(row);
    return () => observer.disconnect();
  }, [key]);

  return (
    <div
      class="cp-tabs cp-tabs--lead cp-accounts"
      role="tablist"
      aria-label="Accounts"
      data-compact={layout.compact || undefined}
      data-settles
      ref={(row) => {
        rowRef.current = row;
        settleChildren(row);
      }}
    >
      <span class="cp-thumb" aria-hidden="true" ref={(thumb) => glideThumb(thumb)} />
      {accounts.map((account) => {
        const { active } = account;
        const name = accountName(account);
        const { ok, title } = accountSwitch(account);
        const headOnly = layout.compact && !active;
        return (
          <button
            key={account.account_id}
            type="button"
            role="tab"
            aria-selected={active}
            aria-haspopup={active ? 'menu' : undefined}
            aria-label={`${name}, ${account.kind === 'microsoft' ? 'Microsoft' : 'Offline'}`}
            data-active={active}
            hidden={behind.has(account)}
            disabled={snapshot.state !== 'ready' || (!active && !ok)}
            title={headOnly ? undefined : active ? `Actions for ${name}` : title}
            onClick={(event) => {
              if (active) openContextMenu(event, accountMenuItems(account), event.currentTarget);
              else void selectAccount(account);
            }}
            onContextMenu={(event) => openContextMenu(event, accountMenuItems(account))}
            {...(headOnly
              ? tipProps(
                  <>
                    {name}
                    <AccountKindChip account={account} />
                  </>,
                )
              : {})}
          >
            <AccountHead account={account} />
            <span class="cp-tab-label">{name}</span>
            <AccountKindMark account={account} />
            {active && <Icon name="dots" size={16} />}
          </button>
        );
      })}
      <button
        ref={moreRef}
        type="button"
        data-more
        hidden={layout.hidden === 0}
        aria-haspopup="listbox"
        aria-expanded={open === 'more'}
        aria-label={`${layout.hidden} more accounts`}
        onClick={() => toggle('more')}
      >
        +{layout.hidden}
      </button>
      <button
        ref={addRef}
        type="button"
        data-add
        aria-haspopup="menu"
        aria-expanded={open === 'add'}
        aria-label="Add account"
        onClick={() => toggle('add')}
        {...tipProps('Add account')}
      >
        <Icon name="plus" size={16} stroke={2.2} />
      </button>
      {open && (
        <Popover anchor={open === 'more' ? moreRef : addRef} onDismiss={close} class="cp-pop cp-menu cp-accounts-pop">
          {open === 'more' ? (
            <AccountList accounts={[...behind]} label="More accounts" onSwitched={close} />
          ) : (
            <AccountAdders onDone={close} />
          )}
        </Popover>
      )}
    </div>
  );
}
