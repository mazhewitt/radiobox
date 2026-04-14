import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    // Default: unit tests only
    include: ['tests/unit/**/*.test.ts'],
    // Integration tests run separately via `npm run test:integration`
    // They require VM_SERVICE_URL env var and a running VM
  },
})
