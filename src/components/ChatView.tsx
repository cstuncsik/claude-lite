import { memo, useEffect, useRef } from "react";
import { useChatsStore } from "../store/chats";
import ReactMarkdown, { type Components } from "react-markdown";
import hljs from "highlight.js";
import MessageInput from "./MessageInput";
import type { Block, Message, PermissionRequest } from "../lib/types";
import "highlight.js/styles/github-dark.css";

// Whether a link in an answer leads elsewhere on the web: the window hands such a link to the
// browser. Any other (a relative path, an unsafe link that was emptied, the app's own address)
// would load in the window, in place of the app.
function isWebLink(href: string) {
	try {
		return /^https?:\/\//i.test(href) && new URL(href).origin !== location.origin;
	} catch {
		return false;
	}
}

const markdownComponents: Components = {
	code({ node, inline, className, children, ...props }: any) {
		return inline ? (
			<code
				className="bg-slate-900/80 text-teal-300 px-1.5 py-0.5 rounded text-sm font-mono"
				{...props}
			>
				{children}
			</code>
		) : (
			<pre className="bg-slate-900/90 rounded-xl p-4 border border-slate-700/50 my-4 overflow-x-auto">
				<code className={className} {...props}>
					{children}
				</code>
			</pre>
		);
	},
	p({ children }) {
		return <p className="mb-4 last:mb-0 leading-7 text-[15px]">{children}</p>;
	},
	h1({ children }) {
		return <h1 className="text-xl font-bold mb-3 mt-6">{children}</h1>;
	},
	h2({ children }) {
		return <h2 className="text-lg font-bold mb-3 mt-5">{children}</h2>;
	},
	h3({ children }) {
		return <h3 className="text-base font-bold mb-2 mt-4">{children}</h3>;
	},
	ul({ children }) {
		return <ul className="space-y-2 my-4 ml-4">{children}</ul>;
	},
	ol({ children }) {
		return <ol className="space-y-2 my-4 ml-4">{children}</ol>;
	},
	li({ children }) {
		return <li className="leading-7">{children}</li>;
	},
	strong({ children }) {
		return <strong className="font-semibold text-white">{children}</strong>;
	},
	a({ href = "", title, children }) {
		if (isWebLink(href)) {
			return (
				<a href={href} title={title}>
					{children}
				</a>
			);
		}
		// No link, but it still says where it pointed.
		return (
			<>
				{children}
				{href && ` (${href})`}
			</>
		);
	},
	blockquote({ children }) {
		return (
			<blockquote className="border-l-4 border-orange-400 pl-4 italic my-4 text-teal-300">
				{children}
			</blockquote>
		);
	},
};

// Memoized, like the two below: a streamed delta changes one block and re-renders them all.
const Markdown = memo(function Markdown({ className = "", children }: { className?: string; children: string }) {
	return (
		<div className={`prose prose-invert max-w-none min-w-0 ${className}`}>
			<ReactMarkdown components={markdownComponents}>{children}</ReactMarkdown>
		</div>
	);
});

/** The one input field that says what a tool call is about, for its collapsed line. */
function toolSummary(input: unknown): string {
	const fields = (input ?? {}) as Record<string, unknown>;
	const main =
		fields.file_path ?? fields.command ?? fields.pattern ?? fields.url ?? fields.query ?? fields.description;
	return typeof main === "string" ? main : "";
}

const toolBody = "px-3 py-2 border-t border-slate-700/60 text-xs font-mono whitespace-pre-wrap break-words max-h-64 overflow-y-auto";

const ToolCall = memo(function ToolCall({ block }: { block: Extract<Block, { type: "tool" }> }) {
	const status = block.result === null ? "…" : block.is_error ? "failed" : "done";
	return (
		<details className="my-2 rounded-lg border border-slate-700/60 bg-slate-900/60 text-sm">
			<summary className="px-3 py-2 cursor-pointer truncate text-slate-400">
				<span className="font-mono font-semibold text-orange-300">{block.name}</span>{" "}
				<span className={block.is_error ? "text-red-300" : "text-teal-500"}>{status}</span>{" "}
				<span className="font-mono">{toolSummary(block.input)}</span>
			</summary>
			<pre className={`${toolBody} text-slate-300`}>{JSON.stringify(block.input, null, 2)}</pre>
			{block.result !== null && (
				<pre className={`${toolBody} ${block.is_error ? "text-red-200" : "text-slate-400"}`}>
					{block.result}
				</pre>
			)}
		</details>
	);
});

const Thinking = memo(function Thinking({ text }: { text: string }) {
	return (
		<details className="my-2 rounded-lg border border-slate-700/60 bg-slate-900/60 text-sm">
			<summary className="px-3 py-2 cursor-pointer text-slate-400">Thinking</summary>
			<div className="px-3 py-2 border-t border-slate-700/60 text-slate-400 whitespace-pre-wrap break-words max-h-64 overflow-y-auto">
				{text}
			</div>
		</details>
	);
});

function Blocks({ blocks }: { blocks: Block[] }) {
	return (
		<>
			{blocks.map((block, index) =>
				block.type === "text" ? (
					<Markdown key={index}>{block.text}</Markdown>
				) : block.type === "thinking" ? (
					<Thinking key={index} text={block.text} />
				) : (
					<ToolCall key={block.id} block={block} />
				),
			)}
		</>
	);
}

/** Shows the whole input: the user has to see what they allow. */
function PermissionPrompt({
	request,
	onAnswer,
}: {
	request: PermissionRequest;
	onAnswer: (requestId: string, allow: boolean) => void;
}) {
	return (
		<div
			role="group"
			aria-label={`Permission for ${request.tool_name}`}
			className="my-2 rounded-lg border border-orange-400/60 bg-orange-500/10 text-sm"
		>
			<p className="px-3 py-2 text-orange-200">
				Claude wants to use{" "}
				<span className="font-mono font-semibold">{request.tool_name}</span>
			</p>
			<pre className={`${toolBody} border-orange-400/30 text-slate-200`}>
				{JSON.stringify(request.input, null, 2)}
			</pre>
			<div className="flex gap-2 px-3 py-2 border-t border-orange-400/30">
				<button
					type="button"
					onClick={() => onAnswer(request.request_id, true)}
					className="px-3 py-1 rounded-lg bg-teal-500 hover:bg-teal-400 text-white font-medium cursor-pointer"
				>
					Allow
				</button>
				<button
					type="button"
					onClick={() => onAnswer(request.request_id, false)}
					className="px-3 py-1 rounded-lg bg-slate-700 hover:bg-slate-600 text-white font-medium cursor-pointer"
				>
					Deny
				</button>
			</div>
		</div>
	);
}

function storedBlocks(json?: string | null): Block[] | null {
	try {
		return json ? JSON.parse(json) : null;
	} catch {
		return null;
	}
}

/** A turn with tool calls or thinking is stored as blocks. Every other message is its text. */
// Memoized: every streamed delta re-renders the list, and stored blocks are parsed on render.
const MessageBody = memo(function MessageBody({ message }: { message: Message }) {
	const blocks = storedBlocks(message.blocks);
	if (blocks) return <Blocks blocks={blocks} />;
	return (
		<Markdown
			className={
				message.role === "user"
					? "prose-p:text-white prose-headings:text-white prose-strong:text-white"
					: ""
			}
		>
			{message.content}
		</Markdown>
	);
});

export default function ChatView() {
	const {
		currentChat,
		messages,
		streamingBlocks,
		streamingChatId,
		turnErrors,
		permissions,
		mcpServers,
		answerPermission,
		isSending,
		error,
	} = useChatsStore();
	const messagesEndRef = useRef<HTMLDivElement>(null);

	const scrollToBottom = () => {
		messagesEndRef.current?.scrollIntoView({ behavior: "smooth" });
	};

	const notConnected = ((currentChat && mcpServers[currentChat.id]) ?? [])
		.filter((server) => server.status !== "connected")
		.map((server) => `${server.name} (${server.status})`)
		.join(", ");

	useEffect(() => {
		scrollToBottom();
	}, [messages, streamingBlocks, permissions, notConnected]);

	useEffect(() => {
		// Highlight code blocks
		document.querySelectorAll("pre code").forEach((block) => {
			hljs.highlightElement(block as HTMLElement);
		});
	}, [messages, streamingBlocks]);

	if (!currentChat) {
		return (
			<div className="flex-1 flex items-center justify-center">
				<div className="text-center px-4">
					<div className="mb-6">
						<svg
							className="w-20 h-20 mx-auto text-slate-700"
							fill="none"
							stroke="currentColor"
							viewBox="0 0 24 24"
						>
							<path
								strokeLinecap="round"
								strokeLinejoin="round"
								strokeWidth={1.5}
								d="M8 12h.01M12 12h.01M16 12h.01M21 12c0 4.418-4.03 8-9 8a9.863 9.863 0 01-4.255-.949L3 20l1.395-3.72C3.512 15.042 3 13.574 3 12c0-4.418 4.03-8 9-8s9 3.582 9 8z"
							/>
						</svg>
					</div>
					<h2 className="text-3xl font-bold bg-gradient-to-r from-teal-300 to-orange-300 bg-clip-text text-transparent mb-3">
						Welcome to Claude Lite
					</h2>
					<p className="text-teal-400 text-lg max-w-md mx-auto">
						Start a conversation by creating a new chat or selecting an existing
						one
					</p>
				</div>
			</div>
		);
	}

	// The running turn shows only in its own chat. After a failure, what streamed stays up.
	const streaming =
		streamingChatId === currentChat.id && (isSending || streamingBlocks.length > 0);

	return (
		<div className="relative grid grid-rows-[1fr_auto] min-h-full overflow-y-auto">
			{/* Messages Container */}
			<div className="px-6 pt-6 pb-4 min-w-0">
				<div className="max-w-5xl w-full mx-auto space-y-4">
					{messages.map((message) => (
						<div
							key={message.id}
							className={`flex ${message.role === "user" ? "justify-end" : "justify-start"} animate-in fade-in slide-in-from-bottom-2 duration-300`}
						>
							<div
								className={`rounded-2xl px-5 py-3 w-full min-w-0 ${
									message.role === "user"
										? "bg-teal-500/35 text-white border border-teal-300/80"
										: "bg-slate-800/80 backdrop-blur text-slate-100 border border-slate-700/50 shadow-lg"
								}`}
							>
								{message.role === "user" && (
									<div className="flex items-center gap-2 mb-2 pb-2 border-b border-teal-400/30">
										<svg
											className="w-5 h-5 text-teal-300"
											fill="none"
											stroke="currentColor"
											viewBox="0 0 24 24"
										>
											<path
												strokeLinecap="round"
												strokeLinejoin="round"
												strokeWidth={2}
												d="M16 7a4 4 0 11-8 0 4 4 0 018 0zM12 14a7 7 0 00-7 7h14a7 7 0 00-7-7z"
											/>
										</svg>
										<span className="text-xs font-semibold text-teal-300 uppercase tracking-wider">
											You
										</span>
										{message.model && (
											<span className="text-xs text-teal-300/60 ml-auto font-mono">
												{message.model
													.replace("claude-", "")
													.replace("-20250929", "")
													.replace("-20250514", "")
													.replace("-20250805", "")}
											</span>
										)}
									</div>
								)}
								{message.role === "assistant" && (
									<div className="flex items-center gap-2 mb-2 pb-2 border-b border-slate-700/50">
										<svg
											className="w-5 h-5 text-orange-300"
											fill="none"
											stroke="currentColor"
											viewBox="0 0 24 24"
										>
											<path
												strokeLinecap="round"
												strokeLinejoin="round"
												strokeWidth={2}
												d="M9.663 17h4.673M12 3v1m6.364 1.636l-.707.707M21 12h-1M4 12H3m3.343-5.657l-.707-.707m2.828 9.9a5 5 0 117.072 0l-.548.547A3.374 3.374 0 0014 18.469V19a2 2 0 11-4 0v-.531c0-.895-.356-1.754-.988-2.386l-.548-.547z"
											/>
										</svg>
										<span className="text-xs font-semibold text-teal-400 uppercase tracking-wider">
											Claude
										</span>
									</div>
								)}

								{/* Display images if present */}
								{message.images &&
									(() => {
										try {
											const images =
												typeof message.images === "string"
													? JSON.parse(message.images)
													: message.images;
											if (Array.isArray(images) && images.length > 0) {
												return (
													<div className="flex flex-wrap gap-2 mb-3">
														{images.map((image: any, idx: number) => (
															<img
																key={idx}
																src={`data:${image.media_type};base64,${image.data}`}
																alt="Attached"
																className="max-w-xs max-h-64 object-contain rounded-lg border border-teal-600"
															/>
														))}
													</div>
												);
											}
										} catch (e) {
											console.error("Failed to parse images:", e);
										}
										return null;
									})()}

								{/* Display documents if present */}
								{message.documents &&
									(() => {
										try {
											const documents =
												typeof message.documents === "string"
													? JSON.parse(message.documents)
													: message.documents;
											if (Array.isArray(documents) && documents.length > 0) {
												return (
													<div className="flex flex-wrap gap-2 mb-3">
														{documents.map((doc: any, idx: number) => (
															<div
																key={idx}
																className="flex items-center gap-2 px-3 py-2 bg-slate-800/50 rounded-lg border border-teal-600"
															>
																<svg
																	className="w-5 h-5 text-teal-300"
																	fill="none"
																	stroke="currentColor"
																	viewBox="0 0 24 24"
																>
																	<path
																		strokeLinecap="round"
																		strokeLinejoin="round"
																		strokeWidth={2}
																		d="M9 12h6m-6 4h6m2 5H7a2 2 0 01-2-2V5a2 2 0 012-2h5.586a1 1 0 01.707.293l5.414 5.414a1 1 0 01.293.707V19a2 2 0 01-2 2z"
																	/>
																</svg>
																<span className="text-sm text-teal-300">
																	{doc.name}
																</span>
															</div>
														))}
													</div>
												);
											}
										} catch (e) {
											console.error("Failed to parse documents:", e);
										}
										return null;
									})()}
								<MessageBody message={message} />
							</div>
						</div>
					))}

					{/* Streaming message or waiting for response */}
					{streaming && (
						<div className="flex justify-start animate-in fade-in slide-in-from-bottom-2 duration-300">
							<div className="w-full min-w-0 rounded-2xl px-5 py-3 bg-slate-800/80 backdrop-blur text-slate-100 border border-slate-700/50 shadow-lg">
								<div className="flex items-center gap-2 mb-2 pb-2 border-b border-slate-700/50">
									<svg
										className={`w-5 h-5 text-orange-300 ${isSending ? "animate-pulse" : ""}`}
										fill="none"
										stroke="currentColor"
										viewBox="0 0 24 24"
									>
										<path
											strokeLinecap="round"
											strokeLinejoin="round"
											strokeWidth={2}
											d="M9.663 17h4.673M12 3v1m6.364 1.636l-.707.707M21 12h-1M4 12H3m3.343-5.657l-.707-.707m2.828 9.9a5 5 0 117.072 0l-.548.547A3.374 3.374 0 0014 18.469V19a2 2 0 11-4 0v-.531c0-.895-.356-1.754-.988-2.386l-.548-.547z"
										/>
									</svg>
									<span className="text-xs font-semibold text-teal-400 uppercase tracking-wider">
										Claude
									</span>
									{/* A failed turn keeps its box, but it is no longer running. */}
									{isSending && (
										<span className="text-xs text-teal-500">
											{streamingBlocks[streamingBlocks.length - 1]?.type === "thinking"
												? "thinking..."
												: "typing..."}
										</span>
									)}
								</div>
								<Blocks blocks={streamingBlocks} />
								{permissions.map((request) => (
									<PermissionPrompt
										key={request.request_id}
										request={request}
										onAnswer={answerPermission}
									/>
								))}
								{isSending &&
									permissions.length === 0 &&
									(streamingBlocks[streamingBlocks.length - 1]?.type === "text" ? (
										<span className="inline-block w-2 h-4 bg-orange-400 animate-pulse ml-1 rounded-sm" />
									) : (
									<div className="flex items-center gap-2 text-teal-400">
										<div className="flex gap-1">
											<span
												className="w-2 h-2 bg-orange-400 rounded-full animate-bounce"
												style={{ animationDelay: "0ms" }}
											></span>
											<span
												className="w-2 h-2 bg-orange-400 rounded-full animate-bounce"
												style={{ animationDelay: "150ms" }}
											></span>
											<span
												className="w-2 h-2 bg-orange-400 rounded-full animate-bounce"
												style={{ animationDelay: "300ms" }}
											></span>
										</div>
									</div>
									))}
							</div>
						</div>
					)}

					{/* Always mounted, so the live region announces. Hidden from sight while empty. */}
					<p role="status" className="px-4 text-xs text-orange-200 break-words empty:sr-only">
						{notConnected ? `MCP servers: ${notConnected}` : null}
					</p>

					{/* The second is why this chat's last turn failed: it stays until its next turn. */}
					{[error, turnErrors[currentChat.id]].map(
						(message, i) =>
							message && (
								<p
									key={i}
									role="alert"
									className="mb-6 px-4 py-3 rounded-xl border border-red-400/40 bg-red-500/10 text-red-200 text-sm break-words"
								>
									{message}
								</p>
							),
					)}

					<div ref={messagesEndRef} />
				</div>
			</div>

			{/* Message Input - Fixed at bottom */}
			<div className="bg-linear-to-b from-teal-950 to-slate-900 px-6 py-4 sticky bottom-0 min-w-0">
				<MessageInput />
			</div>
		</div>
	);
}