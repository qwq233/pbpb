import hljs from 'highlight.js'

const aliases: Record<string, string[]> = {
  python: ['py', 'py3', 'python3', 'pycon'],
  bash: ['sh', 'shell'],
  plaintext: ['txt', 'text'],
}
for (const [languageName, names] of Object.entries(aliases)) {
  hljs.registerAliases(names, { languageName })
}

export const languages = hljs.listLanguages().map(name =>
  [...new Set([name, ...hljs.getLanguage(name)?.aliases ?? [], ...aliases[name] ?? []])])
export default hljs
