import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { defineConfig } from 'vite'
import { languages } from './src/languages.ts'

const styles = 'node_modules/highlight.js/styles'
const themes = readdirSync(styles).filter(file => file.endsWith('.min.css'))
const formats = [['html'], ['txt', 'text'], ['terminal', 'console', 'terminal256', 'terminal16m']]

export default defineConfig({
  plugins: [{
    name: 'pbpb-catalog',
    generateBundle() {
      for (const file of themes) {
        this.emitFile({
          type: 'asset', fileName: 'static/' + file.replace('.min.css', '.css'),
          source: readFileSync(join(styles, file)),
        })
      }
      this.emitFile({
        type: 'asset', fileName: 'catalog.json',
        source: JSON.stringify({
          l: languages, lf: formats, ls: themes.map(file => file.slice(0, -8)),
          aliases: Object.fromEntries(languages.flatMap(names => names.map(name => [name.toLowerCase(), names[0]]))),
          formats: Object.fromEntries(formats.flatMap(names => names.map(name => [name, names[0]]))),
        }),
      })
    },
  }],
  build: {
    // This bundle only runs in the browser. Mantine's "use client" directives are redundant.
    rolldownOptions: { checks: { moduleLevelDirective: false } },
  },
})
