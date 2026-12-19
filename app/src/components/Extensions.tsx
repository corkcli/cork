// VS Code extensions, from Open VSX (the open registry VS Code's own
// forks use): search, install, turn off, remove. Installing goes through
// VS Code's extension services, so dependencies, packs and versions work as
// they do there, and an installed theme, icon theme, language or tool loads
// at once.
import { useEffect, useMemo, useState } from "react";
import { getService, IExtensionsWorkbenchService } from "@codingame/monaco-vscode-api";
import { CancellationToken } from "@codingame/monaco-vscode-api/vscode/vs/base/common/cancellation";
import type { IExtension } from "@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/extensions/common/extensions";
import { ExtensionState } from "@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/extensions/common/extensions";
import { EnablementState } from "@codingame/monaco-vscode-api/vscode/vs/workbench/services/extensionManagement/common/extensionManagement";
import { marked } from "marked";

import { openTab } from "../layout";
import { toast, useStore } from "../store";
import { Icon } from "./bits";

type Service = Awaited<ReturnType<typeof extensionsService>>;
const extensionsService = () => getService(IExtensionsWorkbenchService);

function useExtensions(): { service: Service | null; version: number } {
  const engine = useStore((s) => s.engine);
  const [service, setService] = useState<Service | null>(null);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    if (!engine) return;
    let alive = true;
    let off: { dispose(): void } | null = null;
    void extensionsService().then((s) => {
      if (!alive) return;
      setService(s);
      off = s.onChange(() => setVersion((v) => v + 1));
    });
    return () => {
      alive = false;
      off?.dispose();
    };
  }, [engine]);
  return { service, version };
}

const count = (n?: number) => (n === undefined ? "" : n >= 1_000_000 ? `${(n / 1_000_000).toFixed(1)}M` : n >= 1000 ? `${Math.round(n / 1000)}K` : String(n));

async function install(service: Service, ext: IExtension): Promise<void> {
  const can = await service.canInstall(ext);
  if (can !== true) {
    toast(typeof can === "object" ? can.value.replace(/\[([^\]]+)\]\([^)]+\)/g, "$1") : "This extension cannot be installed here.");
    return;
  }
  try {
    await service.install(ext);
  } catch (error) {
    toast(error instanceof Error ? error.message : "The install did not finish.");
  }
}

function Action({ service, ext }: { service: Service; ext: IExtension }) {
  if (ext.state === ExtensionState.Installing) return <span className="ext-state">Installing…</span>;
  if (ext.state === ExtensionState.Uninstalling) return <span className="ext-state">Removing…</span>;
  if (ext.state === ExtensionState.Installed) {
    if (ext.isBuiltin) return <span className="ext-state">Built in</span>;
    const on = ext.enablementState !== EnablementState.DisabledGlobally && ext.enablementState !== EnablementState.DisabledWorkspace;
    return (
      <span className="ext-actions">
        <button className="btn small ghost" onPointerDown={(e) => e.stopPropagation()} onClick={(e) => (e.stopPropagation(), void service.setEnablement(ext, on ? EnablementState.DisabledGlobally : EnablementState.EnabledGlobally))}>
          {on ? "Turn off" : "Turn on"}
        </button>
        <button className="btn small ghost" onPointerDown={(e) => e.stopPropagation()} onClick={(e) => (e.stopPropagation(), void service.uninstall(ext))}>
          Remove
        </button>
      </span>
    );
  }
  return (
    <button className="btn small primary" onPointerDown={(e) => e.stopPropagation()} onClick={(e) => (e.stopPropagation(), void install(service, ext))}>
      Install
    </button>
  );
}

function Row({ service, ext }: { service: Service; ext: IExtension }) {
  return (
    <div className="ext-row" onPointerDown={(e) => e.button === 0 && openTab({ id: `ext:${ext.identifier.id}`, kind: "extension", extensionId: ext.identifier.id })}>
      {ext.iconUrl ? <img className="ext-icon" src={ext.iconUrl} alt="" loading="lazy" /> : <div className="ext-icon blank"><Icon name="extensions" size={18} /></div>}
      <div className="ext-text">
        <div className="ext-name">
          <span>{ext.displayName || ext.name}</span>
          {ext.installCount !== undefined && (
            <span className="ext-count">
              <Icon name="download" size={10} />
              {count(ext.installCount)}
            </span>
          )}
        </div>
        <div className="ext-desc">{ext.description}</div>
        <div className="ext-foot">
          <span className="ext-pub">{ext.publisherDisplayName || ext.publisher}</span>
          <Action service={service} ext={ext} />
        </div>
      </div>
    </div>
  );
}

export function ExtensionsView() {
  const { service, version } = useExtensions();
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<IExtension[] | null>(null);
  const [popular, setPopular] = useState<IExtension[]>([]);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!service) return;
    void service.queryLocal();
    void service.queryGallery({ pageSize: 30 }, CancellationToken.None).then((pager) => setPopular(pager.firstPage), () => {});
  }, [service]);

  useEffect(() => {
    if (!service) return;
    const text = query.trim();
    if (!text) {
      setResults(null);
      return;
    }
    setLoading(true);
    const timer = window.setTimeout(() => {
      void service.queryGallery({ text, pageSize: 50 }, CancellationToken.None).then(
        (pager) => {
          setResults(pager.firstPage);
          setLoading(false);
        },
        () => setLoading(false),
      );
    }, 220);
    return () => window.clearTimeout(timer);
  }, [service, query]);

  const installed = useMemo(() => (service ? service.local.filter((e) => !e.isBuiltin) : []), [service, version]);
  const installedIds = new Set(installed.map((e) => e.identifier.id.toLowerCase()));

  return (
    <div className="extensions">
      <div className="view-search">
        <Icon name="search" size={13} />
        <input placeholder="Search Open VSX" value={query} onChange={(e) => setQuery(e.target.value)} spellCheck={false} />
        {loading && <span className="spin small" />}
      </div>
      <div className="ext-list">
        {!service && <div className="muted pad">Starting…</div>}
        {service && results && (
          <>
            {results.map((ext) => (
              <Row key={ext.identifier.id} service={service} ext={ext} />
            ))}
            {!results.length && !loading && <div className="muted pad">Nothing on Open VSX matches “{query}”.</div>}
          </>
        )}
        {service && !results && (
          <>
            <div className="list-head">Installed {installed.length ? <span className="tag">{installed.length}</span> : null}</div>
            {installed.length ? installed.map((ext) => <Row key={ext.identifier.id} service={service} ext={ext} />) : <div className="muted pad">Themes, icon themes, languages, snippets, keymaps and tools from VS Code's marketplace work here. Search above.</div>}
            <div className="list-head">Popular</div>
            {popular
              .filter((e) => !installedIds.has(e.identifier.id.toLowerCase()))
              .map((ext) => (
                <Row key={ext.identifier.id} service={service} ext={ext} />
              ))}
          </>
        )}
      </div>
    </div>
  );
}

/** One extension, as a tab: what it is and its README. */
export function ExtensionPage({ id }: { id: string }) {
  const { service, version } = useExtensions();
  const [ext, setExt] = useState<IExtension | null>(null);
  const [readme, setReadme] = useState<string>("");
  useEffect(() => {
    if (!service) return;
    const local = service.local.find((e) => e.identifier.id.toLowerCase() === id.toLowerCase());
    if (local) setExt(local);
    else void service.getExtensions([{ id }], CancellationToken.None).then((found) => setExt(found[0] ?? null), () => {});
  }, [service, id, version]);
  useEffect(() => {
    if (!ext?.hasReadme()) return;
    void ext.getReadme(CancellationToken.None).then((md) => setReadme(marked.parse(md, { async: false }) as string), () => {});
  }, [ext]);
  if (!service || !ext) return <div className="muted pad">Loading…</div>;
  const page = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src https: data:; style-src 'unsafe-inline'"><style>
    body{font:13px/1.6 -apple-system,system-ui,sans-serif;color:${getComputedStyle(document.body).getPropertyValue("--text")};background:transparent;margin:0;padding:4px 2px 40px}
    a{color:${getComputedStyle(document.body).getPropertyValue("--focus")}}img{max-width:100%}code,pre{font:12px ui-monospace,Menlo,monospace}pre{padding:10px;border-radius:6px;overflow:auto;background:rgba(127,127,127,.12)}
    h1,h2,h3{font-weight:600}h1{font-size:20px}h2{font-size:16px}table{border-collapse:collapse}td,th{border:1px solid rgba(127,127,127,.25);padding:4px 8px}</style>${readme}`;
  return (
    <div className="ext-page">
      <div className="ext-hero">
        {ext.iconUrl ? <img className="ext-icon big" src={ext.iconUrl} alt="" /> : <div className="ext-icon big blank"><Icon name="extensions" size={30} /></div>}
        <div>
          <h1>{ext.displayName || ext.name}</h1>
          <div className="ext-meta">
            <span>{ext.publisherDisplayName || ext.publisher}</span>
            {ext.installCount !== undefined && <span>{count(ext.installCount)} installs</span>}
            <span>v{ext.version}</span>
            {ext.categories.slice(0, 3).map((c) => (
              <span key={c} className="tag">
                {c}
              </span>
            ))}
          </div>
          <p>{ext.description}</p>
          <Action service={service} ext={ext} />
        </div>
      </div>
      {readme && <iframe className="readme" sandbox="" srcDoc={page} title="README" />}
    </div>
  );
}
