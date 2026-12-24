import JSZip from 'jszip';

/** Empties the comment parts of a saved file. The engine leaves them as they were when no comment is left. */
export async function emptyComments(buffer: ArrayBuffer): Promise<ArrayBuffer> {
  const zip = await JSZip.loadAsync(buffer);
  let changed = false;
  for (const part of zip.file(/^word\/comments\w*\.xml$/)) {
    const xml = await part.async('text');
    const empty = xml.replace(/(<(\w+:comments\w*)\b[^>]*>)[\s\S]+<\/\2>/, '$1</$2>');
    if (empty === xml) continue;
    zip.file(part.name, empty);
    changed = true;
  }
  return changed ? zip.generateAsync({ type: 'arraybuffer', compression: 'DEFLATE' }) : buffer;
}
