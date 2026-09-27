import type { FastifyInstance } from 'fastify'
import { getPage } from './browser.js'
import { handleLoginRedirect } from './auth.js'
import { searchCandidates, resolveOnDemand, ResolveNotFoundError } from './resolver/vpidExtraction.js'
import { gotoDomContentLoaded } from './navigation.js'
import { BBC_SOUNDS_SEARCH } from './urls.js'
import { errorHandlerFor } from './errorMapping.js'

/**
 * Register the raw browser-automation routes: POST /navigate, /snapshot,
 * /action, /search, /evaluate and GET /resolve/on-demand.
 *
 * /snapshot and /evaluate are debug-only (no production caller): they register
 * only when `debugRoutes` is true (RADIOBOX_RESOLVER_DEBUG_ROUTES=1, read once
 * in index.ts); otherwise they are absent and Fastify answers 404.
 */
export interface BrowserRoutesOptions {
  debugRoutes: boolean
}

export function registerBrowserRoutes(app: FastifyInstance, opts: BrowserRoutesOptions): void {
  // ── /navigate ────────────────────────────────────────────────────────────────

  app.post('/navigate', {
      errorHandler: errorHandlerFor('browser'),
    schema: {
      body: { type: 'object', required: ['url'], properties: { url: { type: 'string' } } },
    },
  }, async (req, reply) => {
    const { url } = req.body as { url: string }
    const page = await getPage()
    const response = await gotoDomContentLoaded(page, url)
    if (!response) throw new Error('Navigation returned no response')

    await handleLoginRedirect(page, url)

    return { url: page.url(), title: await page.title(), status: response.status() }
  })

  if (opts.debugRoutes) {
    // ── /snapshot ─────────────────────────────────────────────────────────────────

    app.post('/snapshot', {
        errorHandler: errorHandlerFor('browser'),
      schema: {
        body: {
          type: 'object',
          properties: { selector: { type: 'string' } },
        },
      },
    }, async (req, reply) => {
      const { selector = 'body' } = (req.body as { selector?: string }) ?? {}
      const page = await getPage()
      const locator = page.locator(selector)
      const count = await locator.count()
      if (count === 0) return reply.status(404).send({ error: `No element matches selector: ${selector}` })
      const yaml = await locator.first().ariaSnapshot()
      return { selector, snapshot: yaml }
    })
  }

  // ── /action ───────────────────────────────────────────────────────────────────

  app.post('/action', {
      errorHandler: errorHandlerFor('browser'),
    schema: {
      body: {
        type: 'object',
        required: ['role', 'name'],
        properties: {
          role: { type: 'string' },
          name: { type: 'string' },
        },
      },
    },
  }, async (req, reply) => {
    const { role, name } = req.body as { role: string; name: string }
    const page = await getPage()
    // Support regex: /pattern/flags syntax or auto-detect metacharacters
    const regexMatch = name.match(/^\/(.+)\/([gimsuy]*)$/)
    const nameMatch = regexMatch
      ? new RegExp(regexMatch[1], regexMatch[2])
      : /[.*+?^${}()|[\]\\]/.test(name) ? new RegExp(name) : name
    const locator = page.getByRole(role as any, { name: nameMatch })
    const count = await locator.count()
    if (count === 0) return reply.status(404).send({ error: `No element with role="${role}" name="${name}"` })
    await locator.first().click()
    return { ok: true, role, name }
  })

  // ── /search ───────────────────────────────────────────────────────────────────

  app.post('/search', {
      errorHandler: errorHandlerFor('search'),
    schema: {
      body: { type: 'object', required: ['query'], properties: { query: { type: 'string' } } },
    },
  }, async (req, reply) => {
    const { query } = req.body as { query: string }
    const page = await getPage()
    const searchUrl = BBC_SOUNDS_SEARCH + encodeURIComponent(query)
    await gotoDomContentLoaded(page, searchUrl)
    await handleLoginRedirect(page, searchUrl)

    // Prefer specific results region, then main, then body
    const resultsLocator = page.locator('[data-testid="search-results"], [role="list"]')
    const resultsCount = await resultsLocator.count()
    let snapshot: string
    if (resultsCount > 0) {
      snapshot = await resultsLocator.first().ariaSnapshot()
    } else {
      const mainLocator = page.locator('main')
      snapshot = (await mainLocator.count()) > 0
        ? await mainLocator.first().ariaSnapshot()
        : await page.locator('body').ariaSnapshot()
    }
    return { query, url: page.url(), snapshot }
  })

  app.get('/resolve/on-demand', {
      errorHandler: errorHandlerFor('onDemand'),
    schema: {
      querystring: { type: 'object', required: ['query'], properties: { query: { type: 'string' } } },
    },
  }, async (req, reply) => {
    const { query } = req.query as { query: string }
    const page = await getPage()
    const candidates = await searchCandidates(page, query)
    const chosen = candidates[0]
    if (!chosen) throw new ResolveNotFoundError(`No matching programme found for query: ${query}`)
    return await resolveOnDemand(page, chosen)
  })

  if (opts.debugRoutes) {
    // ── /evaluate ─────────────────────────────────────────────────────────────────

    app.post('/evaluate', {
        errorHandler: errorHandlerFor('browser'),
      schema: {
        body: { type: 'object', required: ['script'], properties: { script: { type: 'string' } } },
      },
    }, async (req, reply) => {
      const { script } = req.body as { script: string }
      const page = await getPage()
      const result = await page.evaluate(script)
      return { result }
    })
  }
}
