import type { Component } from "./components.ts";

function escapeHtml(value: string) {
  return value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

export function gallery(
  components: readonly Pick<Component, "name" | "group" | "description">[],
  failures: readonly { name: string; reason: string }[],
  hasGrid: boolean,
): string {
  const groups = Map.groupBy(components, (component) => component.group);
  const sections = Array.from(groups, ([group, members]) => {
    const cards = members.map(({ name, description }) => {
      const file = `${encodeURIComponent(name)}.png`;
      return `<figure><a href="${file}"><img src="${file}" loading="lazy" alt="${escapeHtml(name)} at full size"></a>
<figcaption><strong>${escapeHtml(name)}</strong><br>${escapeHtml(description)}</figcaption></figure>`;
    });
    return `<section><h2>${escapeHtml(group)}</h2><div class="grid">${cards.join("\n")}</div></section>`;
  });
  const errors = failures.map(({ name, reason }) => `<li><b>${escapeHtml(name)}</b> — ${escapeHtml(reason)}</li>`);
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Tohru desktop components</title>
<style>
*{box-sizing:border-box}body{margin:0 auto;padding:clamp(16px,4vw,56px);max-width:1600px;background:#171724;color:#ededf7;font:1rem/1.5 system-ui,sans-serif}
h1,h2{line-height:1.2}h2{margin-top:2.5rem}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,300px),1fr));gap:1rem}
figure{margin:0;border:1px solid #444458;border-radius:8px;overflow:hidden;background:#222231}
figure a{display:grid;place-items:center;height:200px;background:#11111a}img{width:100%;height:100%;object-fit:contain;min-height:0}
figcaption{padding:1rem;color:#c6c6d4}strong{color:white}a{color:#afd7ff}a:focus-visible{outline:3px solid #afd7ff;outline-offset:-3px}
</style></head><body><main><h1>Tohru desktop components</h1><p>${components.length} captured ·
${hasGrid ? '<a href="all.png">Open full grid</a> · ' : ''}<a href="manifest.json">Capture manifest</a></p>
${errors.length ? `<section><h2>Capture failures</h2><ul>${errors.join("\n")}</ul></section>` : ""}
${sections.join("\n")}</main></body></html>\n`;
}
