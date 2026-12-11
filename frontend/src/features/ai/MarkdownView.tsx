import { Fragment, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { JSONContent } from "@tiptap/react";
import { sanitizeDocument } from "../../editor/sanitize";
import { aiApi } from "./aiApi";

interface MarkdownViewProps {
  markdown: string;
  /** Il testo sta ancora arrivando: la conversione è diradata. */
  streaming?: boolean;
  /** Gli a capo semplici restano a capo (risposte della chat). */
  keepLineBreaks?: boolean;
  /** Sostituisce parti di testo, per esempio le citazioni `[1]`. */
  renderText?: (text: string) => ReactNode;
}

const STREAM_INTERVAL_MS = 200;

/**
 * Testo dell'AI mostrato formattato come lo sarà nella nota: usa la stessa
 * conversione dell'inserimento. Costruisce solo elementi React dai nodi
 * ammessi, quindi l'HTML eventualmente scritto dal modello non arriva mai
 * alla pagina.
 */
export default function MarkdownView({ markdown, streaming, keepLineBreaks, renderText }: MarkdownViewProps) {
  const [content, setContent] = useState<JSONContent[] | null>(null);
  const latest = useRef(0);
  const lastRun = useRef(0);

  useEffect(() => {
    const convert = () => {
      lastRun.current = Date.now();
      const run = ++latest.current;
      void aiApi
        .markdownToDocument(markdown, keepLineBreaks)
        .then((document) => {
          if (latest.current === run) setContent(sanitizeDocument(document as JSONContent).content ?? []);
        })
        .catch(() => {
          // Senza conversione resta visibile il testo così com'è.
          if (latest.current === run) setContent(null);
        });
    };
    const wait = streaming ? Math.max(0, STREAM_INTERVAL_MS - (Date.now() - lastRun.current)) : 0;
    if (wait === 0) {
      convert();
      return;
    }
    const timer = window.setTimeout(convert, wait);
    return () => window.clearTimeout(timer);
  }, [markdown, streaming, keepLineBreaks]);

  useEffect(
    () => () => {
      latest.current = -1;
    },
    [],
  );

  const text = renderText ?? ((value: string) => value);
  if (!content) return <div className="ai-rich ai-rich-plain">{text(markdown)}</div>;
  return <div className="ai-rich">{renderNodes(content, text)}</div>;
}

type RenderText = (text: string) => ReactNode;

function renderNodes(nodes: JSONContent[] | undefined, text: RenderText): ReactNode {
  return nodes?.map((node, index) => <Fragment key={index}>{renderNode(node, text)}</Fragment>);
}

function renderNode(node: JSONContent, text: RenderText): ReactNode {
  const children = () => renderNodes(node.content, text);
  switch (node.type) {
    case "text":
      return renderMarks(node, text);
    case "hardBreak":
      return <br />;
    case "paragraph":
      return <p>{children()}</p>;
    case "heading": {
      const level = Math.min(6, Math.max(1, Number(node.attrs?.level) || 1));
      const Heading = `h${level}` as "h1";
      return <Heading>{children()}</Heading>;
    }
    case "bulletList":
      return <ul>{children()}</ul>;
    case "orderedList":
      return <ol start={Number(node.attrs?.start) || 1}>{children()}</ol>;
    case "listItem":
      return <li>{children()}</li>;
    case "taskList":
      return <ul className="ai-rich-tasks">{children()}</ul>;
    case "taskItem":
      return (
        <li>
          <input checked={Boolean(node.attrs?.checked)} disabled readOnly type="checkbox" />
          <div>{children()}</div>
        </li>
      );
    case "blockquote":
      return <blockquote>{children()}</blockquote>;
    case "codeBlock":
      return (
        <pre>
          <code>{node.content?.map((child) => child.text ?? "").join("")}</code>
        </pre>
      );
    case "horizontalRule":
      return <hr />;
    case "table":
      return (
        <div className="ai-rich-table">
          <table>
            <tbody>{children()}</tbody>
          </table>
        </div>
      );
    case "tableRow":
      return <tr>{children()}</tr>;
    case "tableHeader":
      return <th>{children()}</th>;
    case "tableCell":
      return <td>{children()}</td>;
    default:
      return children();
  }
}

function renderMarks(node: JSONContent, text: RenderText): ReactNode {
  const marks = node.marks ?? [];
  const isCode = marks.some((mark) => mark.type === "code");
  let output: ReactNode = isCode ? node.text : text(node.text ?? "");
  for (const mark of [...marks].reverse()) {
    switch (mark.type) {
      case "bold":
        output = <strong>{output}</strong>;
        break;
      case "italic":
        output = <em>{output}</em>;
        break;
      case "strike":
        output = <s>{output}</s>;
        break;
      case "underline":
        output = <u>{output}</u>;
        break;
      case "superscript":
        output = <sup>{output}</sup>;
        break;
      case "subscript":
        output = <sub>{output}</sub>;
        break;
      case "code":
        output = <code>{output}</code>;
        break;
      case "link": {
        const href = String(mark.attrs?.href ?? "");
        output = (
          <a
            href={href}
            onClick={(event) => {
              event.preventDefault();
              void invoke("open_note_link", { href }).catch(() => undefined);
            }}
            title={href}
          >
            {output}
          </a>
        );
        break;
      }
    }
  }
  return output;
}
