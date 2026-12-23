import { toggleBulletList, toggleNumberedList } from '@eigenpal/docx-editor-core/prosemirror/commands';
import JSZip from 'jszip';
import type { EditorView } from 'prosemirror-view';

/** Lists the reader started in this editor: `w:numId` to whether it is bulleted. */
export type NewLists = Map<number, boolean>;

/**
 * The core commands always write list 1 (bullets) or 2 (numbers), whatever those numbers mean in the
 * file. This keeps their tracked-change handling and gives the paragraphs the list just above when it
 * is of the same kind, else a list of their own, which `defineNewLists` describes on save.
 */
export function toggleList(
  view: EditorView,
  bullet: boolean,
  fileNumIds: number[],
  newLists: NewLists
): void {
  const { $from, from, to } = view.state.selection;
  const own = $from.parent.attrs;
  const off = own.numPr?.numId > 0 && !!own.listIsBullet === bullet;

  let numId = 0;
  if (!off) {
    const index = $from.index($from.depth - 1);
    const above = index > 0 ? $from.node($from.depth - 1).child(index - 1).attrs : null;
    if (above?.numPr?.numId > 0 && !!above?.listIsBullet === bullet) {
      numId = above?.numPr.numId;
    } else {
      numId = Math.max(0, ...fileNumIds, ...newLists.keys()) + 1;
      newLists.set(numId, bullet);
    }
  }

  const toggle = bullet ? toggleBulletList : toggleNumberedList;
  toggle(view.state, (tr) => {
    tr.doc.nodesBetween(from, to, (node, pos) => {
      if (node.type.name !== 'paragraph') return;
      tr.setNodeMarkup(pos, undefined, {
        ...node.attrs,
        numPr: off ? null : { numId, ilvl: node.attrs.numPr?.ilvl ?? 0 },
        listIsBullet: off ? null : bullet,
        listNumFmt: off || bullet ? null : 'decimal',
        listMarker: null,
      });
    });
    view.dispatch(tr);
  });
}

const PART = 'word/numbering.xml';
const RELS = 'word/_rels/document.xml.rels';
const TYPES = '[Content_Types].xml';
const W = 'http://schemas.openxmlformats.org/wordprocessingml/2006/main';
const REL_TYPE = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering';
const CONTENT_TYPE =
  'application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml';

function abstractNum(id: number, bullet: boolean): string {
  const levels = Array.from({ length: 9 }, (_, i) => {
    const format = bullet ? 'bullet' : ['decimal', 'lowerLetter', 'lowerRoman'][i % 3];
    const text = bullet ? ['•', '◦', '▪'][i % 3] : `%${i + 1}.`;
    return `<w:lvl w:ilvl="${i}"><w:start w:val="1"/><w:numFmt w:val="${format}"/><w:lvlText w:val="${text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="${720 * (i + 1)}" w:hanging="360"/></w:pPr></w:lvl>`;
  });
  // Readers take two lists without an `nsid` for the same list.
  const nsid = crypto.getRandomValues(new Uint32Array(1))[0].toString(16).padStart(8, '0').toUpperCase();
  return `<w:abstractNum w:abstractNumId="${id}"><w:nsid w:val="${nsid}"/><w:multiLevelType w:val="hybridMultilevel"/>${levels.join('')}</w:abstractNum>`;
}

const ids = (xml: string, pattern: RegExp) =>
  Array.from(xml.matchAll(pattern), (match) => Number(match[1]));

/** Describes, in the saved file, each new list its text uses. Without this Word shows no marker. */
export async function defineNewLists(
  buffer: ArrayBuffer,
  newLists: NewLists
): Promise<ArrayBuffer> {
  if (newLists.size === 0) return buffer;
  const zip = await JSZip.loadAsync(buffer);
  const parts = zip.file(/^word\/(document|header\d*|footer\d*|footnotes|endnotes)\.xml$/);
  const used = new Set(
    (await Promise.all(parts.map((part) => part.async('text')))).flatMap((xml) =>
      ids(xml, /<w:numId w:val="(\d+)"/g)
    )
  );

  const existing = await zip.file(PART)?.async('text');
  let xml = existing ?? `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:numbering xmlns:w="${W}"></w:numbering>`;
  xml = xml.replace(/<w:numbering([^>]*)\/>/, '<w:numbering$1></w:numbering>');
  const defined = new Set(ids(xml, /<w:num [^>]*?w:numId="(\d+)"/g));
  const missing = [...newLists].filter(([numId]) => used.has(numId) && !defined.has(numId));
  if (missing.length === 0) return buffer;

  let nextAbstract = Math.max(-1, ...ids(xml, /<w:abstractNum [^>]*?w:abstractNumId="(\d+)"/g)) + 1;
  let abstracts = '';
  let nums = '';
  for (const [numId, bullet] of missing) {
    abstracts += abstractNum(nextAbstract, bullet);
    nums += `<w:num w:numId="${numId}"><w:abstractNumId w:val="${nextAbstract}"/></w:num>`;
    nextAbstract += 1;
  }
  // The schema wants every abstractNum before the first num, and only the clean-up mark after the last.
  const end = xml.search(/<w:numIdMacAtCleanup|<\/w:numbering>/);
  const firstNum = xml.search(/<w:num /);
  const split = firstNum < 0 ? end : firstNum;
  zip.file(PART, xml.slice(0, split) + abstracts + xml.slice(split, end) + nums + xml.slice(end));

  if (existing === undefined) {
    const types = (await zip.file(TYPES)?.async('text')) ?? '';
    zip.file(
      TYPES,
      types.replace('</Types>', `<Override PartName="/${PART}" ContentType="${CONTENT_TYPE}"/></Types>`)
    );
    const rels =
      (await zip.file(RELS)?.async('text')) ??
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"></Relationships>';
    const rId = Math.max(0, ...ids(rels, /Id="rId(\d+)"/g)) + 1;
    zip.file(
      RELS,
      rels
        .replace(/<Relationships([^>]*)\/>/, '<Relationships$1></Relationships>')
        .replace(
          '</Relationships>',
          `<Relationship Id="rId${rId}" Type="${REL_TYPE}" Target="numbering.xml"/></Relationships>`
        )
    );
  }
  return zip.generateAsync({ type: 'arraybuffer', compression: 'DEFLATE' });
}
