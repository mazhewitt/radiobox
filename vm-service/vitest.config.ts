import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    include: ['tests/**/*.test.ts', 'tests/**/*.integration.test.ts'],
    env: {},
    envFile: '.env',
  },
})
