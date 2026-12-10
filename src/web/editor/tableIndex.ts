import { markdownLanguage } from '@codemirror/lang-markdown';
import { Text } from '@codemirror/state';
import type { Transaction } from '@codemirror/state';
import type { SyntaxNode } from '@lezer/common';
import { markdownDocument, reuseMarkdownDocument } from './markdownNodes';
import { readTable } from './tableSource';
import type { TableSource } from './tableSource';
import type { TablePreviewSource } from './tablePreviewSource';

export interface IndexedTable {
  readonly from: number;
  readonly to: number;
  readonly preview: TablePreviewSource;
  readonly data: TableSource | null;
}

const indexes = new WeakMap<Text, readonly IndexedTable[]>();

function shiftTable(table: IndexedTable, delta: number): IndexedTable {
  const { data } = table;
  const shift = <T extends { from: number; to: number }>(range: T): T =>
    ({ ...range, from: range.from + delta, to: range.to + delta });
  return { ...shift(table), data: data && { ...data, rows: data.rows.map(shift), delimiter: shift(data.delimiter) } };
}

export function reuseTableIndex(transaction: Transaction): void {
  const paragraph = reuseMarkdownDocument(transaction);
  const previous = indexes.get(transaction.startState.doc);
  if (!paragraph || !previous) return;
  const delta = transaction.newDoc.length - transaction.startState.doc.length;
  const { from, to } = paragraph;
  // Изменение HTML может открыть блок, который поглотит следующие таблицы.
  if (transaction.startState.doc.sliceString(from, to).includes('<') ||
    transaction.newDoc.sliceString(from, to + delta).includes('<')) return;
  indexes.set(transaction.newDoc, delta ? previous.map(table =>
    table.from >= to ? shiftTable(table, delta) : table) : previous);
}

function indexTable(doc: Text, parsed: Text, node: SyntaxNode): IndexedTable | null {
  const header = node.getChild('TableHeader');
  const separator = node.getChild('TableDelimiter');
  if (!header || !separator) return null;
  const delimiter = parsed.sliceString(separator.from, separator.to);
  const data = readTable(doc, node, parsed);
  const first = parsed.lineAt(node.from);
  const last = parsed.lineAt(node.to);
  return {
    from: doc.line(first.number).from + node.from - first.from,
    to: doc.line(last.number).to,
    data,
    preview: {
      header: parsed.sliceString(header.from, header.to),
      delimiter,
      rows: node.getChildren('TableRow').map(row => parsed.sliceString(row.from, row.to)),
      width: data?.width ?? Math.max(1, delimiter.match(/-+/g)?.length ?? 0),
      definitions: markdownDocument(doc).definitionSource
    }
  };
}

export function tableIndex(doc: Text): readonly IndexedTable[] {
  const cached = indexes.get(doc);
  if (cached) return cached;
  const tables: IndexedTable[] = [];
  const raw = doc.toString();
  // Блочные декорации нужны до измерения окна. Lezer разбирает LF,
  // а диапазоны таблиц относятся к неизменённому исходнику редактора.
  if (raw.includes('|')) {
    const source = raw.replace(/\r\n/g, '\n');
    const parsed = source === raw ? doc : Text.of(source.split('\n'));
    markdownLanguage.parser.parse(source).iterate({
      enter(node) {
        if (node.name !== 'Table') return;
        const table = indexTable(doc, parsed, node.node);
        if (table) tables.push(table);
        return false;
      }
    });
  }
  indexes.set(doc, tables);
  return tables;
}
