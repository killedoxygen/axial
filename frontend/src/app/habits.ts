import { local, saveLocalState } from './local-state';

/**
 * Counts what the user has done, so that a tip only comes to those it helps. A new key needs no
 * registration; name it `area.what`.
 */
export type Habit = 'create.by-hand' | 'create.quick' | 'tip.quick-create' | 'tip.windows-firewall';

export function habit(key: Habit): number {
  return local.habits[key] ?? 0;
}

export function noteHabit(key: Habit): void {
  local.habits = { ...local.habits, [key]: habit(key) + 1 };
  saveLocalState();
}

/** True the first time only. */
export function firstTime(key: Habit): boolean {
  if (habit(key) > 0) return false;
  noteHabit(key);
  return true;
}
