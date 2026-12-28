import React, { useEffect, useMemo, useRef, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { Check, Copy } from "lucide-react";
import { useBobTransport } from "../transport";
import { highlightCode } from "../utils/highlight";

interface MarkdownProps {
  content: string;
}

const CodeBlock: React.FC<{ language?: string; code: string }> = ({
  language,
  code,
}) => {
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  }, []);

  const highlighted = useMemo(() => highlightCode(code, language), [code, language]);

  const handleCopy = () => {
    navigator.clipboard?.writeText(code).catch(() => {});
    setCopied(true);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      copyTimerRef.current = null;
      setCopied(false);
    }, 1600);
  };

  return (
    <div className="code-block-wrap">
      <div className="code-block-head">
        <span>{language || "text"}</span>
        <button
          type="button"
          className="btn-ghost"
          style={{ height: 22, padding: "0 6px", fontSize: 11 }}
          onClick={handleCopy}
        >
          {copied ? <Check size={12} /> : <Copy size={12} />}
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre>
        {highlighted ? (
          <code
            className="hljs"
            dangerouslySetInnerHTML={{ __html: highlighted }}
          />
        ) : (
          <code>{code}</code>
        )}
      </pre>
    </div>
  );
};

function webUrl(href: string | undefined): string | null {
  if (!href || !/^https?:\/\/[^/\\\s]/i.test(href)) return null;
  try {
    return new URL(href).href;
  } catch {
    return null;
  }
}

export const Markdown: React.FC<MarkdownProps> = React.memo(({ content }) => {
  const { openExternalUrl } = useBobTransport();

  return (
    <div className="prose">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          a({ node, href, ...props }) {
            if (!openExternalUrl) return <a {...props} href={href} />;

            const handleClick = async (event: React.MouseEvent<HTMLAnchorElement>) => {
              event.preventDefault();
              if (event.button !== 0 && event.button !== 1) return;
              const url = webUrl(href);
              if (!url) return;
              try {
                await openExternalUrl(url);
              } catch (error) {
                console.warn("Failed to open link in default browser", error);
              }
            };

            return <a {...props} href={href} onClick={handleClick} onAuxClick={handleClick} />;
          },
          code({ className, children, ...rest }) {
            const match = /language-([\w-]+)/.exec(className || "");
            const raw = String(children).replace(/\n$/, "");
            const isBlock = Boolean(match) || raw.includes("\n");
            if (isBlock) {
              return <CodeBlock language={match?.[1]} code={raw} />;
            }
            return (
              <code className={className} {...rest}>
                {children}
              </code>
            );
          },
          pre({ children }) {
            return <>{children}</>;
          },
        }}
      >
        {content}
      </ReactMarkdown>
    </div>
  );
});

Markdown.displayName = "Markdown";
