import { openExternalURL } from '../platform/native';
import { errMessage, toast } from './toast';

export async function openLink(url: string | undefined, what: string): Promise<void> {
  if (!url) return;
  try {
    await openExternalURL(url);
  } catch (err: unknown) {
    toast(`Could not open ${what}: ${errMessage(err)}`, 'err');
  }
}
