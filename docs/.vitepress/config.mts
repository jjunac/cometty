import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vitepress'

export default defineConfig({
  title: 'cometty',
  description: 'A fast, GPU-accelerated terminal emulator built for everyday workflows',
  head: [
    ['link', { rel: 'icon', type: 'image/png', href: '/favicon.png' }],
    ['link', { rel: 'apple-touch-icon', href: '/favicon.png' }],
  ],
  ignoreDeadLinks: [
    // Links relative to repository files outside docs/ (source, configs, root markdowns, etc.)
    (link) =>
      link.startsWith('../../') ||
      ((link.startsWith('../') || link.startsWith('./../')) &&
        !link.startsWith('../guide/') &&
        !link.startsWith('../dev/')),
  ],
  vite: {
    resolve: {
      alias: [
        {
          // Home feature grid with the benchmark card (theme/HomeFeatures.vue).
          find: /^.*\/VPHomeFeatures\.vue$/,
          replacement: fileURLToPath(new URL('./theme/HomeFeatures.vue', import.meta.url)),
        },
      ],
    },
  },
  themeConfig: {
    nav: [
      { text: 'Home', link: '/' },
      { text: 'User Guide', link: '/guide/', activeMatch: '^/guide/' },
      { text: 'Configuration', link: '/guide/configuration' },
      { text: 'Developer Docs', link: '/dev/', activeMatch: '^/dev/' },
    ],
    socialLinks: [
      { icon: 'github', link: 'https://github.com/jjunac/cometty' },
    ],
    search: {
      provider: 'local',
    },
    sidebar: {
      '/guide/': [
        {
          text: 'Getting Started',
          items: [
            { text: 'Overview', link: '/guide/' },
            { text: 'Installation & Launching', link: '/guide/installation' },
          ],
        },
        {
          text: 'Features & Workflows',
          items: [
            { text: 'Tabs, Background Tabs & Panes', link: '/guide/tabs-and-panes' },
            { text: 'Scrollback, Search & Links', link: '/guide/search-and-links' },
            { text: 'Shell Integration (OSC 133)', link: '/guide/shell-integration' },
            { text: 'Themes, Fonts & Appearance', link: '/guide/themes-and-appearance' },
            { text: "Sessions, Updates & What's New", link: '/guide/sessions-and-updates' },
          ],
        },
        {
          text: 'Reference & Troubleshooting',
          items: [
            { text: 'Performance Benchmarks', link: '/guide/performance' },
            { text: 'Keyboard & Mouse Shortcuts', link: '/guide/shortcuts' },
            { text: 'Configuration Reference', link: '/guide/configuration' },
            { text: 'Logs, Safety & Troubleshooting', link: '/guide/troubleshooting' },
          ],
        },
      ],
      '/dev/': [
        {
          text: 'Overview & Workflow',
          items: [
            { text: 'Developer Overview', link: '/dev/' },
            { text: 'Development & Verification', link: '/dev/development' },
            { text: 'Architecture', link: '/dev/architecture' },
          ],
        },
        {
          text: 'Core Subsystems',
          items: [
            { text: 'Terminal Model', link: '/dev/terminal' },
            { text: 'PTY Transport & Lifecycle', link: '/dev/pty' },
            { text: 'Rendering', link: '/dev/rendering' },
            { text: 'Interaction', link: '/dev/interaction' },
            { text: 'Updates', link: '/dev/update' },
          ],
        },
        {
          text: 'Performance & Diagnostics',
          items: [
            { text: 'Memory', link: '/dev/memory' },
            { text: 'Performance', link: '/dev/performance' },
            { text: 'Idle CPU & Energy', link: '/dev/idle' },
            { text: 'Throughput', link: '/dev/throughput' },
          ],
        },
      ],
    },
    outline: {
      level: [2, 3],
    },
  },
})
