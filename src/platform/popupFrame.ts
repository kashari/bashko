type FrameBinding = { attach(host: Window): void; detach(host: Window): void };

const documents = new Map<Document, number>();
const bindings = new Set<FrameBinding>();

/** Register before moving a panel: its frame can reload and send ready immediately. */
export function registerFrameDocument(doc: Document): () => void {
  const host = doc.defaultView;
  if (!host || doc === document) return () => {};
  const count = documents.get(doc) ?? 0;
  documents.set(doc, count + 1);
  if (!count) for (const binding of bindings) binding.attach(host);
  let live = true;
  return () => {
    if (!live) return;
    live = false;
    const remaining = (documents.get(doc) ?? 1) - 1;
    if (remaining) documents.set(doc, remaining);
    else {
      documents.delete(doc);
      for (const binding of bindings) binding.detach(host);
    }
  };
}
