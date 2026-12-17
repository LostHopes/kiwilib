import { Plugin } from "@opencode/plugin"

// Defense-in-depth guard for every subagent in this repo (the OpenCode V2
// equivalent of a PreToolUse hook). Agent `permissions:` remain the primary
// enforcement; this plugin re-checks edit targets at tool-execution time
// (ctx.tool.hook "execute.before") and at permission-evaluation time
// (ctx.permission.hook "evaluate"), so a misconfigured agent rule cannot
// silently widen a subagent's edit footprint.
//
// Primary agents (build, plan) pass through untouched. Maintenance agents
// have no tools. Any other subagent not listed here fails closed (no edits).

const ALLOWLIST: Record<string, string[]> = {
  "devops-engineer": [".github/**", "scripts/**"],
  "business-analyst": ["docs/**"],
  "rust-developer": ["src/**", "tests/**", "test/**", "Cargo.toml"],
  "quality-engineer": [],
  "rust-code-reviewer": [],
}

const PASS_THROUGH = new Set(["build", "plan"])
const EDIT_TOOLS = new Set(["edit", "write", "patch", "apply_patch"])
const PATH_KEYS = ["path", "filePath", "file_path", "filepath", "target", "filename", "file", "uri"]

function normalize(raw: string, roots: string[]): string {
  let p = raw.trim().replace(/\\/g, "/")
  if (p.startsWith("file://")) p = p.slice("file://".length)
  for (const root of roots) {
    const r = root.replace(/\\/g, "/").replace(/\/$/, "")
    if (r && (p === r || p.startsWith(`${r}/`))) {
      p = p.slice(r.length).replace(/^\//, "")
      break
    }
  }
  const parts: string[] = []
  for (const seg of p.split("/")) {
    if (seg === "" || seg === ".") continue
    if (seg === "..") parts.push("..")
    else parts.push(seg)
  }
  return parts.join("/")
}

function matches(pattern: string, path: string): boolean {
  if (pattern.endsWith("/**")) {
    const dir = pattern.slice(0, -3)
    return path === dir || path.startsWith(`${dir}/`)
  }
  return path === pattern
}

function escapesRoot(path: string): boolean {
  return path === ".." || path.startsWith("../")
}

function blockedReason(agent: string, paths: string[]): string | null {
  const allow = ALLOWLIST[agent] ?? []
  for (const raw of paths) {
    const path = raw
    if (escapesRoot(path) || !allow.some((pattern) => matches(pattern, path))) {
      const footprint = allow.length ? allow.join(", ") : "(no edits allowed)"
      return `Blocked by subagent-guard: agent "${agent}" may not edit "${raw}". Allowed edit footprint: ${footprint}.`
    }
  }
  return null
}

function collectPatchHeaderPaths(value: unknown, out: string[], depth: number): void {
  if (depth > 4 || typeof value !== "string") return
  for (const line of value.split("\n")) {
    const m = line.match(/^\*\*\* (?:Add|Update|Delete) File: (.+)$/)
    if (m) out.push(m[1].trim())
  }
}

function extractPaths(input: unknown, roots: string[]): string[] {
  if (!input || typeof input !== "object") return []
  const record = input as Record<string, unknown>
  const paths: string[] = []
  for (const key of PATH_KEYS) {
    const v = record[key]
    if (typeof v === "string" && v) paths.push(normalize(v, roots))
  }
  if (paths.length === 0) {
    for (const v of Object.values(record)) collectPatchHeaderPaths(v, paths, 0)
    return paths
  }
  for (const v of Object.values(record)) collectPatchHeaderPaths(v, paths, 0)
  return [...new Set(paths)]
}

export default Plugin.define({
  id: "tui-wiki.subagent-guard",
  setup(ctx) {
    const location = (ctx as any).location ?? {}
    const roots: string[] = [
      location.project?.canonical,
      location.project?.directory,
      location.directory,
    ].filter((r): r is string => typeof r === "string" && r.length > 0)

    const sessionAgent = new Map<string, string>()
    const agentOf = async (event: any): Promise<string | undefined> => {
      const direct = event?.agent ?? event?.agentID ?? event?.agentId
      if (typeof direct === "string" && direct) return direct
      const sessionID = event?.sessionID ?? event?.sessionId
      if (typeof sessionID !== "string" || !sessionID) return undefined
      const cached = sessionAgent.get(sessionID)
      if (cached) return cached
      try {
        const session: any = await ctx.session.get({ sessionID })
        const agent = session?.agent ?? session?.agentID ?? session?.agentId
        if (typeof agent === "string" && agent) sessionAgent.set(sessionID, agent)
        return typeof agent === "string" ? agent : undefined
      } catch {
        return undefined
      }
    }

    const guardApplicable = (agent: string) =>
      !PASS_THROUGH.has(agent) && agent !== "title" && agent !== "summary" && agent !== "compaction"

    // PreToolUse equivalent: inspect/reject tool input before execution.
    ctx.tool
      ?.hook("execute.before", async (event: any) => {
        if (!EDIT_TOOLS.has(event.tool)) return
        const agent = await agentOf(event)
        if (!agent || !guardApplicable(agent)) return
        const paths = extractPaths(event.input, roots)
        const reason = blockedReason(agent, paths)
        if (reason) throw new Error(reason)
      })
      ?.catch?.((e: unknown) => console.error("subagent-guard: tool hook failed to register", e))

    // Permission-evaluation equivalent: escalate allow/ask to deny using the
    // documented event shape ({ agent, action, resources }).
    ctx.permission
      ?.hook("evaluate", async (event: any) => {
        if (event.action !== "edit") return
        const agent: string | undefined = event.agent
        if (!agent || !guardApplicable(agent)) return
        const paths = (event.resources ?? []).map((r: string) => normalize(String(r), roots))
        const reason = blockedReason(agent, paths)
        if (reason) {
          event.effect = "deny"
          event.message = reason
        }
      })
      ?.catch?.((e: unknown) => console.error("subagent-guard: permission hook failed to register", e))
  },
})
