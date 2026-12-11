import type { JSONContent } from "@tiptap/react";
import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import type { EditorState } from "@tiptap/pm/state";
import { CellSelection } from "@tiptap/pm/tables";

export interface AiRange {
  from: number;
  to: number;
  /** Contenuto dell'intervallo come documento, da inviare all'AI. */
  document: JSONContent;
  scope: "selection" | "note";
}

const doc = (content: JSONContent[]): JSONContent => ({ type: "doc", content });

function blocks(node: ProseMirrorNode): JSONContent[] {
  return (node.toJSON() as JSONContent).content ?? [];
}

/**
 * Parte della nota su cui lavora l'AI: la selezione oppure tutta la nota.
 * Più celle selezionate valgono come l'intera tabella, che è l'unità che
 * l'AI può riscrivere senza romperne la struttura.
 */
export function aiRange(state: EditorState): AiRange {
  const { selection } = state;
  const whole: AiRange = {
    from: 0,
    to: state.doc.content.size,
    document: doc(blocks(state.doc)),
    scope: "note",
  };
  if (selection instanceof CellSelection) {
    const $cell = selection.$anchorCell;
    const table = $cell.node(-1);
    return {
      from: $cell.before(-1),
      to: $cell.after(-1),
      document: doc([table.toJSON() as JSONContent]),
      scope: "selection",
    };
  }
  const { from, to, $from } = selection;
  if (selection.empty || !state.doc.textBetween(from, to, "\n", "\n").trim()) return whole;
  const depth = $from.sharedDepth(to);
  const parent = $from.node(depth);
  const start = $from.start(depth);
  const part = parent.cut(from - start, to - start);
  let content: JSONContent[];
  if (parent.type.name === "codeBlock") content = [part.toJSON() as JSONContent];
  else if (parent.isTextblock) content = [{ type: "paragraph", content: blocks(part) }];
  // Più voci di un elenco: serve anche l'elenco che le contiene.
  else if (/List$/.test(parent.type.name)) content = [part.toJSON() as JSONContent];
  else content = blocks(part);
  return { from, to, document: doc(content), scope: "selection" };
}

/** L'intervallo contiene elementi che l'AI non riceve (testi cifrati e
 *  immagini): sostituirlo li cancellerebbe. */
export function hasContentHiddenFromAi(root: ProseMirrorNode, from: number, to: number): boolean {
  let found = false;
  root.nodesBetween(from, to, (node) => {
    if (node.type.name === "encryptedText" || node.type.name === "image") found = true;
    return !found;
  });
  return found;
}
