// Stage the repository's canonical install.sh into the built docs assets so
// https://cometty.jjunac.com/install.sh always serves the current script
// without keeping a second copy in docs/.
import { copyFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const docsDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const source = path.join(docsDir, '..', 'install.sh')
const dest = path.join(docsDir, '.vitepress', 'dist', 'install.sh')

await copyFile(source, dest)
