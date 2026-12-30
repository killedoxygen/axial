import type { JSX } from 'preact';
import { memo } from 'preact/compat';
import { useMemo } from 'preact/hooks';
import { Empty } from '../../../ui/Atoms';
import { classifyLogText, logLineMatchesFilter } from '../logs';
import type { ClassifiedLogLine, LogFilter } from '../logs';

/** Minecraft's `[time] [thread/LEVEL]: message`; any other line is all message. */
const LINE = /^\[(\d{1,2}:\d{2}:\d{2}(?:\.\d+)?)\] \[([^\]]+)\]:? ?(.*)$/;

/** One line of a log. A tail read again repeats nearly every line; only the ones that differ are drawn again. */
export const LogLine = memo(
  function LogLine({ line }: { line: ClassifiedLogLine }): JSX.Element {
    const [, time = '', source = '', message = line.text] = LINE.exec(line.text) ?? [];
    return (
      <div class="cp-log-line" data-kind={line.kind}>
        <span class="cp-log-time">{time}</span>
        <span class="cp-log-source" title={source} aria-label={`${line.kind} log line`}>
          {source}
        </span>
        <span class="cp-log-text">{message || ' '}</span>
      </div>
    );
  },
  (last, next) => last.line.text === next.line.text && last.line.kind === next.line.kind,
);

export function LogLines({ text, filter }: { text: string; filter: LogFilter }): JSX.Element {
  const lines = useMemo(() => classifyLogText(text), [text]);
  const filteredLines = useMemo(() => lines.filter((line) => logLineMatchesFilter(line, filter)), [filter, lines]);

  if (lines.length === 0) {
    return <Empty title="Nothing in this log yet" />;
  }
  if (filteredLines.length === 0) {
    return <Empty title="No lines match">Try a different filter.</Empty>;
  }
  return (
    <div class="cp-log" role="log" aria-label="Log preview">
      {filteredLines.map((line) => (
        <LogLine line={line} key={line.index} />
      ))}
    </div>
  );
}
