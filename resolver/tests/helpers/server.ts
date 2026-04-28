import type { FastifyInstance } from 'fastify'

export interface TestServer {
  baseUrl: string
  close: () => Promise<void>
}

export async function startTestServer(app: FastifyInstance): Promise<TestServer> {
  await app.listen({ host: '127.0.0.1', port: 0 })
  const address = app.server.address()
  if (!address || typeof address === 'string') {
    throw new Error('Failed to obtain ephemeral test server port')
  }

  return {
    baseUrl: `http://127.0.0.1:${address.port}`,
    close: async () => {
      await app.close()
    },
  }
}
