import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const DEFAULT_TMPDIR = path.join(os.homedir(), '.cache', 'radiobox', 'tmp')

function canUseTempDir(dir: string | undefined): dir is string {
  if (!dir) {
    return false
  }

  try {
    fs.mkdirSync(dir, { recursive: true })
    fs.accessSync(dir, fs.constants.W_OK)
    return true
  } catch {
    return false
  }
}

const fallbackTmpDir = process.env.RESOLVER_TMPDIR ?? DEFAULT_TMPDIR
const candidateTmpDir = [
  process.env.RESOLVER_TMPDIR,
  process.env.TMPDIR,
  process.env.TMP,
  process.env.TEMP,
  fallbackTmpDir,
].find(canUseTempDir)

if (!candidateTmpDir) {
  throw new Error(`resolver could not find a writable temp directory (tried ${fallbackTmpDir})`)
}

process.env.TMPDIR = candidateTmpDir
process.env.TMP = candidateTmpDir
process.env.TEMP = candidateTmpDir