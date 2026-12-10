import { isolateHistory, redo, undo } from '@codemirror/commands';
import type { EditorState, Range } from '@codemirror/state';
import { Decoration, WidgetType } from '@codemirror/view';
import type { EditorView } from '@codemirror/view';
import { Checkbox } from '@heroui/react';
import type { SyntaxNode } from '@lezer/common';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import type { Root } from 'react-dom/client';

type TaskMarker = '[ ]' | '[x]' | '[X]';
interface TaskCheckbox {
  readonly position: number;
  readonly marker: TaskMarker;
  readonly label: string;
  readonly readOnly: boolean;
}

interface MountedCheckbox {
  readonly root: Root;
  widget: TaskCheckboxWidget;
}

const mounts = new WeakMap<HTMLElement, MountedCheckbox>();
const completed = Decoration.mark({ class: 'lp-completed-task' });

function runHistory(view: EditorView, event: KeyboardEvent) {
  if (view.state.readOnly || !(event.metaKey || event.ctrlKey) || event.altKey) return;
  const key = event.key.toLowerCase();
  if (key !== 'z' && key !== 'y') return;
  event.preventDefault();
  (key === 'y' || event.shiftKey ? redo : undo)(view);
}

class TaskCheckboxWidget extends WidgetType {
  constructor(readonly task: TaskCheckbox) { super(); }

  override eq(other: TaskCheckboxWidget) {
    const { task } = this;
    return task.position === other.task.position && task.marker === other.task.marker &&
      task.label === other.task.label && task.readOnly === other.task.readOnly;
  }

  override toDOM(view: EditorView) {
    const element = view.contentDOM.ownerDocument.createElement('span');
    element.className = 'lp-task-checkbox';
    element.contentEditable = 'false';
    element.addEventListener('keydown', event => runHistory(view, event));
    mounts.set(element, { root: createRoot(element), widget: this });
    this.updateDOM(element, view);
    return element;
  }

  override updateDOM(element: HTMLElement, view: EditorView) {
    const mount = mounts.get(element);
    if (!mount) return false;
    mount.widget = this;
    queueMicrotask(() => {
      if (mounts.get(element)?.widget !== this) return;
      const { label, readOnly, marker } = this.task;
      flushSync(() => mount.root.render(
        <Checkbox aria-label={label} isSelected={marker !== '[ ]'} isDisabled={readOnly}
          onChange={selected => this.toggle(view, element, selected)}>
          <Checkbox.Content className="min-h-6 min-w-6 justify-center">
            <Checkbox.Control><Checkbox.Indicator /></Checkbox.Control>
          </Checkbox.Content>
        </Checkbox>
      ));
    });
    return true;
  }

  private toggle(view: EditorView, element: HTMLElement, selected: boolean) {
    const { position, marker } = this.task;
    if (mounts.get(element)?.widget !== this || view.state.readOnly ||
      view.state.sliceDoc(position, position + 3) !== marker) return;
    view.dispatch({
      changes: { from: position + 1, to: position + 2, insert: selected ? 'x' : ' ' },
      annotations: isolateHistory.of('full'),
      userEvent: 'input'
    });
  }

  override destroy(element: HTMLElement) {
    const mount = mounts.get(element);
    mounts.delete(element);
    if (mount) queueMicrotask(() => mount.root.unmount());
  }
}

export function decorateTask(state: EditorState, task: SyntaxNode, marks: Range<Decoration>[]) {
  const listMark = task.prevSibling;
  const marker = task.getChild('TaskMarker');
  if (listMark?.name !== 'ListMark' || !marker) return;
  const token = state.sliceDoc(marker.from, marker.to);
  if (token !== '[ ]' && token !== '[x]' && token !== '[X]') return;
  if (token !== '[ ]' && marker.to < task.to) marks.push(completed.range(marker.to, task.to));
  if (!state.readOnly && state.selection.ranges.some(range => range.to > listMark.from && range.from < marker.to)) return;
  const label = state.sliceDoc(marker.to, task.to).trim() || 'Задача Markdown';
  const widget = new TaskCheckboxWidget({ position: marker.from, marker: token, label, readOnly: state.readOnly });
  marks.push(Decoration.replace({ widget }).range(listMark.from, marker.to));
}
