import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { Text } from '@codemirror/state';
import type { SyntaxNode } from '@lezer/common';
import { readTable } from './tableSource';
import type { TableSource } from './tableSource';
import type { TablePreviewSource } from './tablePreviewSource';

export interface IndexedTable {
  readonly from: number;
  readonly to: number;
  readonly preview: Omit<TablePreviewSource, 'definitions'>;
  readonly data: TableSource | null;
}

// Lezer определяет только границы таблиц. Inline-разметку для общего
// индекса разбирает mdast; виджет получает неизменённый текст ячеек.
const tableParser = markdown({
  base: markdownLanguage,
  extensions: {
    parseInline: [{ name: 'TableIndexText', before: 'Escape', parse: context => context.end }]
  }
}).language.parser;

export function shiftTable(table: IndexedTable, delta: number): IndexedTable {
  const { data } = table;
  const shift = <T extends { from: number; to: number }>(range: T): T =>
    ({ ...range, from: range.from + delta, to: range.to + delta });
  return { ...shift(table), data: data && { ...data, rows: data.rows.map(shift), delimiter: shift(data.delimiter) } };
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
      width: data?.width ?? Math.max(1, delimiter.match(/-+/g)?.length ?? 0)
    }
  };
}

export function readTables(doc: Text, raw: string): readonly IndexedTable[] {
  // В разделителе Lezer обязательно есть и дефис, и вертикальная черта.
  if (!/^(?=[^\n]*-)[^\n]*\|/m.test(raw)) return [];
  // После последней черты новая таблица невозможна, но её строки могут
  // продолжаться до пустой строки даже без черт.
  const blankLine = /\n[ \t]*\r?\n/g;
  blankLine.lastIndex = raw.lastIndexOf('|');
  const end = blankLine.exec(raw);
  const prefix = end ? raw.slice(0, blankLine.lastIndex) : raw;
  // Блочные декорации нужны до измерения окна. Lezer разбирает LF,
  // а диапазоны таблиц относятся к неизменённому исходнику редактора.
  const source = prefix.replace(/\r\n/g, '\n');
  const parsed = source === prefix ? doc : Text.of(source.split('\n'));
  const tables: IndexedTable[] = [];
  tableParser.parse(source).iterate({
    enter(node) {
      if (node.name !== 'Table') return;
      const table = indexTable(doc, parsed, node.node);
      if (table) tables.push(table);
      return false;
    }
  });
  return tables;
}
