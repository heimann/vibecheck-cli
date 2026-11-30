#!/usr/bin/env node
// Claim real-click-opens-collection: in a real browser, at a desktop and a
// phone width, a click on each collection's name lands on it and opens it.
// The Play tests can't see this: they send the click to the button whatever
// the page's layout and CSS put on top of it.
//
// Builds the app, serves the build, and drives headless Chromium with
// agent-browser, which refuses a click whose point is covered by another
// element, as a person's click would land there instead.
import { execFileSync, spawn } from "node:child_process"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const app = join(dirname(fileURLToPath(import.meta.url)), "../..")
const port = 41000 + (process.pid % 1000)
const session = `vibecheck-real-click-${process.pid}`
const browser = (...args) =>
  execFileSync("agent-browser", ["--session", session, ...args], { encoding: "utf8" }).trim()

execFileSync("pnpm", ["exec", "vite", "build", "--logLevel", "error"], { cwd: app, stdio: "inherit" })
const server = spawn("pnpm", ["exec", "vite", "preview", "--host", "127.0.0.1", "--port", String(port), "--strictPort"], {
  cwd: app,
  stdio: "ignore",
  detached: true
})
const failures = []
try {
  const url = `http://127.0.0.1:${port}/`
  for (let i = 0; i < 50; i++) {
    try {
      await fetch(url)
      break
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 100))
    }
  }
  for (const [width, height] of [[1280, 800], [390, 844]]) {
    browser("open", url)
    browser("set", "viewport", String(width), String(height))
    browser("wait", "nav button:nth-of-type(2)")
    // agent-browser prints the result as JSON, and the script returns JSON.
    const names = JSON.parse(JSON.parse(browser(
      "eval",
      "JSON.stringify([...document.querySelectorAll('nav button')].slice(1).map((b) => b.textContent))"
    )))
    if (names.length === 0) failures.push(`${width}px: no collections on screen`)
    for (const [index, name] of names.entries()) {
      try {
        browser("click", `nav button:nth-of-type(${index + 2})`)
      } catch (error) {
        failures.push(`${width}px: real click missed "${name}": ${String(error.stderr || error.stdout || error).trim().split("\n")[0]}`)
        continue
      }
      const heading = browser("get", "text", "main h2")
      if (heading !== name) failures.push(`${width}px: real click on "${name}" opened "${heading}"`)
    }
    console.log(`${width}px: clicked ${names.length} collections`)
  }
} finally {
  try {
    browser("close")
  } catch {}
  process.kill(-server.pid)
}
for (const failure of failures) console.error(failure)
process.exit(failures.length === 0 ? 0 : 1)
