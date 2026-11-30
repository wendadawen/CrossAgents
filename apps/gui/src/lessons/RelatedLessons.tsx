// The records a failed task may be related to (docs/tasks/LESSONS.md).

import type { RelatedLesson } from "@bindings/RelatedLesson";
import { shortId } from "./lessons";
import "../expertise.css";
import "./lessons.css";

export function RelatedLessons({ list }: { list: RelatedLesson[] }) {
  if (!list.length) return null;
  return (
    <div className="msg-card related-lessons">
      <p className="muted small">只是词语对上了，不代表它的处理适用这里；先看它的条件。</p>
      <ul className="lesson-sources">
        {list.map((l) => (
          <li key={l.id}>
            <code title={l.id}>{shortId(l.id)}</code>
            <a href="#/lessons">{l.title}</a>
            {l.matched.map((m) => (
              <span key={m} className="exp-tag">
                {m}
              </span>
            ))}
          </li>
        ))}
      </ul>
    </div>
  );
}
