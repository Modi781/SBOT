// Markdown renderer for IM bubbles and reports.
//
// Parsing is delegated to the `marked` lexer (MIT, v12.0.2, installed through
// apps/mobile/package.json): it
// handles CommonMark/GFM block and inline structure, including nested lists,
// tables, task lists, fences and inline emphasis. This file only maps the
// resulting token tree onto native Text/View nodes, so no HTML is involved
// and untrusted message text is never interpreted as markup.
//
// It is deliberately pure: long-message collapse and expansion live in the
// caller because NSH list rows are recycled and per-row state would reset.

import { Text, View, type JSX } from "nsh";
import { lexer, type Token, type Tokens } from "marked";
import { fontFamily, fontSize as scale, monoFamily, palette, radius } from "../theme";

const COLLAPSE_CHARS = 1_200;
const COLLAPSE_LINES = 18;
/** Parsed token trees are immutable per content string; keep recent ones. */
const TOKEN_CACHE_LIMIT = 200;

/** Parameters for the per-message collapse control. */
export const MARKDOWN_COLLAPSE = {
  maxChars: COLLAPSE_CHARS,
  maxLines: COLLAPSE_LINES,
};

type RenderContext = {
  color: string;
  size: number;
  mono?: boolean;
};

const tokenCache = new Map<string, Token[]>();

function tokensFor(source: string): Token[] {
  const cached = tokenCache.get(source);
  if (cached) return cached;
  const tokens = lexer(source) as Token[];
  if (tokenCache.size >= TOKEN_CACHE_LIMIT) tokenCache.clear();
  tokenCache.set(source, tokens);
  return tokens;
}

function bodyFont(ctx: RenderContext): string {
  return ctx.mono ? monoFamily : fontFamily;
}

/** Child tokens of a token, when it has any. Marked's `Generic` member keeps
 *  the union from narrowing on `type`, so helpers keep the casts explicit. */
function childTokens(token: Token): Token[] | undefined {
  return "tokens" in token && Array.isArray(token.tokens)
    ? (token.tokens as Token[])
    : undefined;
}

function plainText(token: Token): string {
  return "text" in token && typeof token.text === "string" ? token.text : "";
}

function lineHeight(size: number, factor = 1.55): number {
  return Math.round(size * factor);
}

/** Inline tokens become nested Text spans of one paragraph. */
function inlineNodes(tokens: Token[], ctx: RenderContext): JSX.Element[] {
  const nodes: JSX.Element[] = [];
  for (const token of tokens) {
    switch (token.type) {
      case "strong":
        nodes.push(
          <Text style={{ fontWeight: 600 }}>
            {inlineNodes((token as Tokens.Strong).tokens, ctx)}
          </Text>,
        );
        break;
      case "em":
        nodes.push(
          <Text style={{ fontStyle: "italic" }}>
            {inlineNodes((token as Tokens.Em).tokens, ctx)}
          </Text>,
        );
        break;
      case "del":
        nodes.push(
          <Text style={{ textDecorationLine: "line-through" }}>
            {inlineNodes((token as Tokens.Del).tokens, ctx)}
          </Text>,
        );
        break;
      case "codespan":
        nodes.push(
          <Text
            style={{
              fontFamily: monoFamily,
              fontSize: Math.max(8.5, ctx.size - 0.5),
              color: palette.accent,
            }}
          >
            {(token as Tokens.Codespan).text}
          </Text>,
        );
        break;
      case "br":
        nodes.push(<Text>{"\n"}</Text>);
        break;
      case "link": {
        const link = token as Tokens.Link;
        nodes.push(
          <Text
            style={{
              color: palette.blue,
              textDecorationLine: "underline",
            }}
          >
            {link.tokens.length ? inlineNodes(link.tokens, ctx) : link.text}
          </Text>,
        );
        break;
      }
      case "image":
        nodes.push(
          <Text style={{ color: palette.blue }}>
            {(token as Tokens.Image).text || "图片"}
          </Text>,
        );
        break;
      case "escape":
      case "html":
        nodes.push(<Text>{plainText(token)}</Text>);
        break;
      case "text": {
        const children = childTokens(token);
        if (children?.length) {
          nodes.push(...inlineNodes(children, ctx));
        } else {
          nodes.push(<Text>{plainText(token)}</Text>);
        }
        break;
      }
      default:
        if ("raw" in token && token.raw) nodes.push(<Text>{token.raw}</Text>);
    }
  }
  return nodes;
}

function paragraph(text: string, ctx: RenderContext): JSX.Element {
  return (
    <Text
      style={{
        fontFamily: bodyFont(ctx),
        fontSize: ctx.size,
        lineHeight: lineHeight(ctx.size),
        color: ctx.color,
      }}
    >
      {text}
    </Text>
  );
}

function CodeBlock(props: { text: string; lang?: string; ctx: RenderContext }): JSX.Element {
  return (
    <View
      style={{
        backgroundColor: palette.bg,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: radius.sm,
        paddingHorizontal: 8,
        paddingVertical: 6,
        marginVertical: 2,
      }}
    >
      {props.lang ? (
        <Text
          style={{
            fontFamily: monoFamily,
            fontSize: Math.max(7.5, props.ctx.size - 2),
            color: palette.text3,
            paddingBottom: 3,
          }}
        >
          {props.lang}
        </Text>
      ) : null}
      <Text
        style={{
          fontFamily: monoFamily,
          fontSize: Math.max(8.5, props.ctx.size - 1),
          lineHeight: lineHeight(props.ctx.size, 1.5),
          color: palette.text2,
        }}
      >
        {props.text.replace(/\n$/, "")}
      </Text>
    </View>
  );
}

function ListNode(props: { token: Tokens.List; ctx: RenderContext }): JSX.Element {
  const start = typeof props.token.start === "number" ? props.token.start : 1;
  return (
    <View style={{ gap: 3 }}>
      {props.token.items.map((item, index) => {
        const marker = item.task
          ? item.checked
            ? "☑"
            : "☐"
          : props.token.ordered
            ? `${start + index}.`
            : "•";
        return (
          <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 6 }}>
            <Text
              style={{
                width: props.token.ordered ? 20 : 12,
                fontFamily: props.ctx.mono ? monoFamily : fontFamily,
                fontSize: props.ctx.size - 0.5,
                lineHeight: lineHeight(props.ctx.size),
                color: palette.accent,
              }}
            >
              {marker}
            </Text>
            <View style={{ flex: 1, gap: 2 }}>
              {blockNodes(item.tokens, props.ctx)}
            </View>
          </View>
        );
      })}
    </View>
  );
}

function TableNode(props: { token: Tokens.Table; ctx: RenderContext }): JSX.Element {
  const cell = (tokens: Token[], header: boolean) => (
    <Text
      style={{
        flex: 1,
        fontFamily: bodyFont(props.ctx),
        fontSize: Math.max(8.5, props.ctx.size - 1),
        lineHeight: lineHeight(props.ctx.size, 1.45),
        fontWeight: header ? 600 : 400,
        color: header ? props.ctx.color : palette.text2,
      }}
    >
      {inlineNodes(tokens, props.ctx)}
    </Text>
  );
  return (
    <View
      style={{
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: radius.sm,
        paddingHorizontal: 8,
        paddingVertical: 6,
        gap: 4,
      }}
    >
      <View style={{ flexDirection: "row", gap: 8 }}>
        {props.token.header.map((entry) => cell(entry.tokens, true))}
      </View>
      <View style={{ height: 1, backgroundColor: palette.line }} />
      {props.token.rows.map((row) => (
        <View style={{ flexDirection: "row", gap: 8 }}>
          {row.map((entry) => cell(entry.tokens, false))}
        </View>
      ))}
    </View>
  );
}

/** Block tokens become a vertical stack of text/list/code/table views. */
function blockNodes(tokens: Token[], ctx: RenderContext): JSX.Element[] {
  const nodes: JSX.Element[] = [];
  for (const [index, token] of tokens.entries()) {
    switch (token.type) {
      case "space":
        // A blank line is an explicit paragraph break; lists that directly
        // follow a paragraph stay tight, like the design's message bubbles.
        if (nodes.length && index < tokens.length - 1) {
          nodes.push(<View style={{ height: Math.round(ctx.size * 1.5) }} />);
        }
        break;
      case "def":
        break;
      case "heading": {
        const heading = token as Tokens.Heading;
        const size = heading.depth <= 2 ? ctx.size + 2.5 : ctx.size + 1;
        nodes.push(
          <Text
            style={{
              fontFamily: bodyFont(ctx),
              fontSize: size,
              lineHeight: lineHeight(size, 1.35),
              fontWeight: 600,
              color: ctx.color,
              marginTop: 3,
            }}
          >
            {inlineNodes(heading.tokens, ctx)}
          </Text>,
        );
        break;
      }
      case "paragraph":
        nodes.push(
          <Text
            style={{
              fontFamily: bodyFont(ctx),
              fontSize: ctx.size,
              lineHeight: lineHeight(ctx.size),
              color: ctx.color,
            }}
          >
            {inlineNodes((token as Tokens.Paragraph).tokens, ctx)}
          </Text>,
        );
        break;
      case "text": {
        const children = childTokens(token);
        if (children?.length) {
          nodes.push(
            <Text
              style={{
                fontFamily: bodyFont(ctx),
                fontSize: ctx.size,
                lineHeight: lineHeight(ctx.size),
                color: ctx.color,
              }}
            >
              {inlineNodes(children, ctx)}
            </Text>,
          );
        } else {
          nodes.push(paragraph(plainText(token), ctx));
        }
        break;
      }
      case "code": {
        const code = token as Tokens.Code;
        nodes.push(<CodeBlock text={code.text} lang={code.lang} ctx={ctx} />);
        break;
      }
      case "blockquote":
        nodes.push(
          <View
            style={{
              borderLeftWidth: 2,
              borderLeftColor: palette.accent,
              paddingLeft: 8,
              marginVertical: 1,
              gap: 2,
            }}
          >
            {blockNodes((token as Tokens.Blockquote).tokens, {
              ...ctx,
              color: palette.text2,
            })}
          </View>,
        );
        break;
      case "list":
        nodes.push(<ListNode token={token as Tokens.List} ctx={ctx} />);
        break;
      case "table":
        nodes.push(<TableNode token={token as Tokens.Table} ctx={ctx} />);
        break;
      case "hr":
        nodes.push(
          <View
            style={{
              height: 1,
              backgroundColor: palette.line,
              marginVertical: 4,
            }}
          />,
        );
        break;
      case "html":
        nodes.push(paragraph((token as Tokens.HTML).text, ctx));
        break;
      default:
        if ("raw" in token && token.raw) nodes.push(paragraph(token.raw, ctx));
    }
  }
  return nodes;
}

/** Clip a long message at a line boundary, closing an open code fence so the
 *  collapsed bubble is still valid Markdown. */
export function clipMarkdown(source: string, maxChars = COLLAPSE_CHARS): string {
  if (source.length <= maxChars) return source;
  const cut = source.lastIndexOf("\n", maxChars);
  const prefix = source.slice(0, cut > 0 ? cut : maxChars);
  const fences = (prefix.match(/```/g) ?? []).length;
  return fences % 2 === 1 ? `${prefix}\n\`\`\`` : prefix;
}

/** Whether this content is long enough to start collapsed. */
export function shouldCollapse(source: string): boolean {
  return source.length > COLLAPSE_CHARS || source.split("\n").length > COLLAPSE_LINES;
}

/** Render Markdown as native blocks. The caller controls width and color. */
export function Markdown(props: {
  text: string;
  color: string;
  size: number;
  /** Render body text as monospace (event/inbound cards). */
  mono?: boolean;
}): JSX.Element {
  const ctx: RenderContext = { color: props.color, size: props.size, mono: props.mono };
  let tokens: Token[];
  try {
    tokens = tokensFor(props.text);
  } catch {
    // Never let malformed input blank a message.
    return <Text style={{ color: props.color, fontSize: props.size }}>{props.text}</Text>;
  }
  return <View>{blockNodes(tokens, ctx)}</View>;
}

/** Default body size used by chat bubbles. */
export const MARKDOWN_BODY_SIZE = scale.body;
