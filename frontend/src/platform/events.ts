import { apiEventSourceUrl } from './transport';

/**
 * Follows a stream that begins with everything as it is now. A connection that breaks is opened again, and what it
 * missed comes with its beginning.
 */
export function followEvents<T>(path: string, onValue: (value: T) => void): void {
  if (__AXIAL_MOCK_API__) {
    void import('./mock').then(({ followMock }) => followMock((value) => onValue(value as T)));
    return;
  }
  let failures = 0;

  const again = (): void => {
    window.setTimeout(() => void connect(), Math.min(10_000, 250 * 2 ** failures++));
  };

  const connect = async (): Promise<void> => {
    try {
      const source = new EventSource(await apiEventSourceUrl(path));
      source.onmessage = (event: MessageEvent<string>) => {
        failures = 0;
        onValue(JSON.parse(event.data) as T);
      };
      source.onerror = () => {
        source.close();
        again();
      };
    } catch {
      again();
    }
  };

  void connect();
}
