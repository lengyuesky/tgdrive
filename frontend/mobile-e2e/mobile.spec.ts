import { expect, test, type Page } from '@playwright/test'

function entry(id: number) { return { id, name: `测试文件${id}很长的名称.txt`, is_dir: false, size: 128, created_at: 1, modified_at: 1700000000, sha256: null, favorite: false, has_thumbnail: false } }
async function mock(page: Page, options: { slowUpload?: boolean } = {}) {
  const errors: string[] = []
  const uploads: { dir: string }[] = []
  page.on('pageerror', (error) => {
    // Playwright's WebKit inspector cannot introspect opaque-sandbox frames and reports its own SecurityError.
    if (error.message === 'The operation is insecure.' && error.stack?.includes('web-inspector://bootstrap.js')) return
    if (error.message === "Failed to read the 'localStorage' property from 'Window': The document is sandboxed and lacks the 'allow-same-origin' flag.") return
    // WebKit emits this browser diagnostic during the existing multi-size viewport sweep; it has no app stack.
    if (error.message === 'ResizeObserver loop completed with undelivered notifications.') return
    errors.push(error.message)
  })
  await page.addInitScript(() => localStorage.setItem('tgdrive.install-dismissed', String(Date.now())))
  await page.route('**/admin/api/**', async (route) => {
    const url = new URL(route.request().url())
    if (url.pathname === '/admin/api/auth/me') return route.fulfill({ json: { username: '手机测试' } })
    if (url.pathname === '/admin/api/info') return route.fulfill({ json: { username: '手机测试', configured: true, files: 10000, dirs: 2, total_size: 1280000 } })
    if (url.pathname === '/admin/api/fs/entries') {
      const start = Number(url.searchParams.get('cursor') || 0)
      const entries = url.searchParams.get('kind') === 'dir' ? [] : Array.from({ length: 200 }, (_, index) => entry(start + index + 1))
      return route.fulfill({ json: { path: url.searchParams.get('path'), entries, total: 10000, has_more: entries.length > 0, next_cursor: String(start + 200) } })
    }
    if (url.pathname === '/admin/api/uploads') return route.fulfill({ json: { sessions: [], concurrency: 2, bot_count: 1, retry_after: 0 } })
    if (url.pathname === '/admin/api/fs/exists') return route.fulfill({ json: { existing: [] } })
    if (url.pathname === '/admin/api/fs/instant') {
      uploads.push(route.request().postDataJSON())
      if (options.slowUpload) await new Promise((resolve) => setTimeout(resolve, 2000))
      return route.fulfill({ json: { linked: true, pending: false, entry: entry(1) } })
    }
    if (url.pathname === '/admin/api/shares') return route.fulfill({ json: { items: [{ id: 1, name: '很长的分享文件名'.repeat(8), path: '/文件.txt', token: 'mobile-test', downloads: 0 }] } })
    if (url.pathname === '/admin/api/trash') return route.fulfill({ json: { items: [{ id: 1, name: '已删除文件.txt', orig_path: '/文件夹/已删除文件.txt', size: 128, trashed_at: 1700000000 }] } })
    if (url.pathname === '/admin/api/fs/search') return route.fulfill({ json: { results: [{ ...entry(1), path: '/测试/收藏文件.txt' }] } })
    return route.fulfill({ json: { ok: true } })
  })
  return { errors, uploads }
}
async function openBackTestApp(page: Page) {
  const name = '返回层级测试应用', origin = 'http://127.0.0.1:4179', hash = 'c'.repeat(64)
  const app = {
    manifest: { id: 'ios-back-test', name, version: '1.0.0', description: '测试', contract: { major: 1, minor: 0 }, author: '测试', required_capabilities: [], open_with: { directories: false, extensions: [] }, files: { read: true, write: false }, page: { entry: 'page/index.html' } },
    enabled: true, pinned: false, generation: 'generation-back', state_revision: 'state-back', package: { target: 'linux-arm64', sha256: hash, size: '1' }, installed_at: 1, updated_at: 1,
    scope: { revision: 'scope-back', scope: { mode: 'none' }, roots: [] }, backend: null,
  }
  const asset = `/admin/apps/assets/ios-back-test/${hash}/page/index.html`
  await page.route('**/admin/api/app-center/v1/apps', route => route.fulfill({ json: { apps: [app], root_app: { app_id: null, revision: 'root-back' } } }))
  await page.route('**/admin/api/app-center/v1/catalog', route => route.fulfill({ json: { status: { state: 'disabled' }, result: { catalog: { entries: [] }, incompatible: [] } } }))
  await page.route('**/admin/api/app-center/v1/resource-limits', route => route.fulfill({ json: { memory_bytes: '0', cpu_millis: 0, memory_enforced: false, cpu_enforced: false } }))
  await page.route('**/admin/api/app-center/v1/apps/ios-back-test', route => route.fulfill({ json: app }))
  await page.route('**/admin/api/app-center/v1/apps/ios-back-test/launch', route => route.fulfill({ json: {
    frame_url: `${asset}?policy=abcdef0123456789`,
    bootstrap: { contract: { major: 1, minor: 1 }, app: { id: app.manifest.id, name, version: '1.0.0', generation: app.generation }, session_token: 'test-back-session', expires_at: 0, host_origin: origin, api_base: `${origin}/admin/api/apps/v1/self`, backend_base: null, ui_nonce: 'nonce-back', theme: 'light', launch: { action: 'browse' } },
  } }))
  await page.route('**/admin/apps/assets/**', route => route.fulfill({ contentType: 'text/html', body: `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"></head><body><main><h2>返回应用已渲染</h2><p id="depth"></p><button id="add-layer">打开应用内层</button><button id="close-layer">关闭应用内层</button><button id="request-scope">打开宿主授权层</button><button id="close-app">关闭应用</button></main><script>
    const channel='tgdrive.ui.v1', nonce='nonce-back', waiting=new Map(); let serial=0, depth=0, backs=0
    const render=()=>{document.body.dataset.depth=String(depth);document.body.dataset.backCount=String(backs);document.querySelector('#depth').textContent='层数 '+depth}
    const send=(method,params)=>{const id='back-'+(++serial);if(method==='ui.set_back_depth')waiting.set(id,params.depth);parent.postMessage({type:'request',channel,nonce,id,request:{method,...(params===undefined?{}:{params})}},'*')}
    const report=()=>send('ui.set_back_depth',{depth})
    document.querySelector('#add-layer').onclick=()=>{if(depth<16){depth++;render();report()}}
    document.querySelector('#close-layer').onclick=()=>{if(depth){depth--;render();report()}}
    document.querySelector('#request-scope').onclick=()=>send('ui.request_scope',{reason:'测试宿主弹层优先级',preferred_access:'read_only'})
    document.querySelector('#close-app').onclick=()=>send('ui.close')
    addEventListener('message',event=>{const message=event.data;if(message?.type==='response'){if(waiting.has(message.id)){document.body.dataset.reportedDepth=String(waiting.get(message.id));waiting.delete(message.id)}return}const notice=message?.notice;if(notice?.event==='ui.back'&&depth){depth--;backs++;render();report()}else if(notice?.event==='ui.before_close')send('ui.closed',{close_id:notice.data.close_id})})
    render()
  </script></body></html>` }))
  await page.route('**/admin/api/apps/v1/self/info', route => route.fulfill({ json: { session: 'ok' } }))
  await page.goto('/admin/files/')
  await page.getByRole('navigation', { name: '主导航' }).getByText('应用', { exact: true }).click()
  await page.getByRole('button', { name: `打开 ${name}` }).click()
  const frame = page.frameLocator(`iframe[title="${name}"]`)
  await expect(frame.getByText('返回应用已渲染')).toBeVisible()
  return frame
}
async function noOverflow(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(true)
}
const list = (page: Page) => page.locator('.panel [data-testid="virtual-viewport"]')

test('小屏三标签、视图、多选、操作面板与窄屏管理卡片', async ({ page }, info) => {
  const state = await mock(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/admin/files/测试')
  await expect(page.getByRole('navigation', { name: '主导航' })).toBeVisible()
  await expect(page.locator('[data-entry-id]').first()).toBeVisible()
  for (const width of [320, 375, 390, 430]) {
    await page.setViewportSize({ width, height: 844 })
    await noOverflow(page)
    expect((await list(page).boundingBox())!.height).toBeGreaterThan(450)
    await expect(page.getByRole('button', { name: '上传或新建' })).toBeVisible()
  }
  await page.getByRole('button', { name: '选择', exact: true }).click()
  await page.locator('[data-entry-id="1"] input').check()
  await expect(page.locator('.mobile-selection-bar')).toContainText('1 项')
  await expect(page.locator('.mobile-tabs')).not.toBeVisible()
  await page.getByRole('button', { name: '完成', exact: true }).click()
  await page.getByRole('button', { name: '视图', exact: true }).click()
  await page.getByRole('button', { name: '网格视图', exact: true }).click()
  await page.getByRole('button', { name: '完成', exact: true }).click()
  await expect(page.locator('.directory-row.grid').first()).toBeVisible()
  await page.getByRole('button', { name: /^更多操作 / }).first().click()
  await expect(page.getByRole('button', { name: '重命名', exact: true })).toBeVisible()
  await noOverflow(page)
  await page.keyboard.press('Escape')
  await page.getByRole('navigation').getByText('我的', { exact: true }).click()
  await page.getByRole('button', { name: /分享管理/ }).click()
  await expect(page.locator('.management-card')).toBeVisible()
  await noOverflow(page)
  await page.screenshot({ path: info.outputPath('手机分享管理.png'), animations: 'disabled' })
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: /回收站/ }).click()
  await expect(page.getByRole('button', { name: '恢复', exact: true })).toBeVisible()
  expect(state.errors).toEqual([])
})

test('标签切换保留文件滚动与视图，常驻上传保持目标目录', async ({ page }, info) => {
  const state = await mock(page, { slowUpload: true })
  await page.goto('/admin/files/目标目录')
  await expect(page.locator('[data-entry-id]').first()).toBeVisible()
  await list(page).evaluate((element) => { element.scrollTop = 900 })
  const offset = await list(page).evaluate((element) => element.scrollTop)
  await page.getByRole('button', { name: '上传或新建' }).click()
  const chooser = page.waitForEvent('filechooser')
  await page.getByRole('button', { name: '上传文件或照片' }).click()
  await (await chooser).setFiles({ name: '跨页面上传.txt', mimeType: 'text/plain', buffer: Buffer.from('测试上传') })
  await expect(page.getByRole('dialog', { name: '上传队列' })).toBeVisible()
  await page.keyboard.press('Escape')
  await page.getByRole('navigation').getByText('传输', { exact: true }).click()
  await expect(page.locator('#transfers-panel')).toContainText('跨页面上传.txt')
  await expect(page.locator('#transfers-panel')).toContainText('秒传成功')
  expect(state.uploads).toHaveLength(1)
  expect(state.uploads[0]!.dir).toBe('/目标目录')
  await page.getByRole('navigation').getByText('我的', { exact: true }).click()
  await expect(page).toHaveURL(/\/admin\/me$/)
  await page.getByRole('navigation').getByText('文件', { exact: true }).click()
  await expect(page).toHaveURL(/\/admin\/files\//)
  await expect.poll(() => list(page).evaluate((element) => element.scrollTop)).toBe(offset)
  await noOverflow(page)
  await page.screenshot({ path: info.outputPath('手机文件页.png'), animations: 'disabled' })
  expect(state.errors).toEqual([])
})

test('主屏幕配置、暗色、断网提示和安装说明', async ({ page }) => {
  const state = await mock(page)
  await page.goto('/admin/me')
  expect(await page.locator('meta[name="viewport"]').getAttribute('content')).toContain('viewport-fit=cover')
  await page.getByRole('button', { name: '添加到主屏幕' }).click()
  await expect(page.getByRole('dialog')).toContainText('Safari')
  await page.getByRole('button', { name: '知道了' }).click()
  await page.getByRole('button', { name: '切换暗色' }).click()
  await expect(page.locator('html')).toHaveClass(/dark/)
  await page.context().setOffline(true)
  await expect(page.getByRole('status')).toContainText('网络已断开')
  await page.context().setOffline(false)
  await noOverflow(page)
  expect(state.errors).toEqual([])
})

test('平板、桌面和手机横屏没有横向溢出，模拟安全区不遮挡列表', async ({ page }) => {
  const state = await mock(page)
  await page.goto('/admin/files/适配目录')
  for (const [width, height] of [[768, 1024], [844, 390], [1024, 768], [1440, 1000], [390, 844]] as const) {
    await page.setViewportSize({ width, height })
    await expect(page.locator('.mobile-file-header')).toHaveCount(width <= 767 ? 1 : 0)
    await expect(page.locator('[data-entry-id]').first()).toBeVisible()
    await noOverflow(page)
    expect((await list(page).boundingBox())!.height).toBeGreaterThan(100)
  }
  await page.evaluate(() => {
    for (const [edge, value] of Object.entries({ top: 47, bottom: 34, left: 12, right: 12 })) {
      document.documentElement.style.setProperty(`--safe-${edge}`, `${value}px`)
    }
  })
  const header = (await page.locator('.mobile-file-header').boundingBox())!
  const tabs = (await page.getByRole('navigation', { name: '主导航' }).boundingBox())!
  const viewport = (await list(page).boundingBox())!
  expect(header.y).toBeGreaterThanOrEqual(47)
  expect(header.x).toBeGreaterThanOrEqual(12)
  expect(tabs.height).toBeGreaterThanOrEqual(90)
  expect(viewport.y + viewport.height).toBeLessThanOrEqual(tabs.y + 1)
  await noOverflow(page)
  expect(state.errors).toEqual([])
})

test('应用容器在 iPhone WebKit 中实际渲染 iframe，普通与沉浸布局均扣除模拟安全区', async ({ page }, info) => {
  const state = await mock(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'standalone', { configurable: true, value: true })
  })
  const app = {
    manifest: { id: 'ios-test', name: '安全区测试应用', version: '1.0.0', description: '测试', contract: { major: 1, minor: 0 }, author: '测试', required_capabilities: [], open_with: { extensions: [], directories: false }, files: { read: true, write: false }, page: { entry: 'page/index.html' } },
    enabled: true, pinned: false, generation: 'generation-1', state_revision: 'state-1',
    package: { target: 'linux-arm64', sha256: 'a'.repeat(64), size: '1' }, installed_at: 1, updated_at: 1,
    scope: { revision: 'scope-1', scope: { mode: 'none' }, roots: [] }, backend: null,
  }
  const origin = 'http://127.0.0.1:4179'
  const asset = `/admin/apps/assets/ios-test/${'a'.repeat(64)}/page/index.html`
  await page.route('**/admin/api/app-center/v1/apps/ios-test', (route) => route.fulfill({ json: app }))
  await page.route('**/admin/api/app-center/v1/apps/ios-test/launch', (route) => route.fulfill({ json: {
    frame_url: `${asset}?policy=0123456789abcdef`,
    bootstrap: { contract: { major: 1, minor: 0 }, app: { id: 'ios-test', name: app.manifest.name, version: '1.0.0', generation: 'generation-1' }, session_token: 'test-session', expires_at: 0, host_origin: origin, api_base: `${origin}/admin/api/apps/v1/self`, backend_base: null, ui_nonce: 'nonce-test', theme: 'light', launch: { action: 'browse' } },
  } }))
  await page.route('**/admin/apps/assets/**', (route) => route.fulfill({
    contentType: 'text/html',
    body: `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"><style>html,body{margin:0;width:100%;height:100%;font:16px sans-serif}main{box-sizing:border-box;width:100%;height:100%;padding:12px;background:#fff}button{min-height:44px}</style></head><body><main><p>应用 iframe 页面已真实渲染</p><button id="immersive">开启沉浸</button><script>document.querySelector('#immersive').onclick=()=>parent.postMessage({type:'request',channel:'tgdrive.ui.v1',nonce:'nonce-test',id:'immersive-1',request:{method:'ui.set_immersive',params:{active:true,background:'#e66021'}}},'*')</script></main></body></html>`,
  }))
  await page.route('**/admin/api/apps/v1/self/info', (route) => route.fulfill({ json: { session: 'ok' } }))
  await page.goto('/admin/apps/ios-test')
  const frame = page.frameLocator('iframe[title="安全区测试应用"]')
  await expect(frame.getByText('应用 iframe 页面已真实渲染')).toBeVisible()
  await page.evaluate(() => {
    for (const [edge, value] of Object.entries({ top: 47, right: 12, bottom: 34, left: 12 })) {
      document.documentElement.style.setProperty(`--safe-${edge}`, `${value}px`)
    }
  })
  const content = (await page.locator('iframe').boundingBox())!
  const normalContainer = (await page.locator('.app-container').boundingBox())!
  const tabs = (await page.getByRole('navigation', { name: '主导航' }).boundingBox())!
  expect(normalContainer.y).toBeGreaterThanOrEqual(47)
  expect(content.y).toBeGreaterThanOrEqual(47)
  expect(content.x).toBeGreaterThanOrEqual(0)
  expect(content.x + content.width).toBeLessThanOrEqual(390)
  expect(content.y + content.height).toBeLessThanOrEqual(tabs.y)
  await page.screenshot({ path: info.outputPath('iPhone-WebKit-应用普通状态.png'), animations: 'disabled' })
  await frame.getByRole('button', { name: '开启沉浸' }).click()
  await expect(page.locator('.app-container')).toHaveClass(/immersive/)
  const immersive = (await page.locator('.app-container').boundingBox())!
  const immersiveFrame = (await page.locator('iframe').boundingBox())!
  expect(immersive.x).toBe(0)
  expect(immersive.y).toBe(0)
  expect(immersive.width).toBe(390)
  expect(immersive.height).toBe(844)
  expect(await page.locator('.app-container').evaluate(element => getComputedStyle(element).backgroundColor)).toBe('rgb(230, 96, 33)')
  expect(immersiveFrame.x).toBeGreaterThanOrEqual(12)
  expect(immersiveFrame.y).toBeGreaterThanOrEqual(47)
  expect(immersiveFrame.x + immersiveFrame.width).toBeLessThanOrEqual(390 - 12)
  expect(immersiveFrame.y + immersiveFrame.height).toBeLessThanOrEqual(844 - 34)
  await page.screenshot({ path: info.outputPath('iPhone-WebKit-应用沉浸状态.png'), animations: 'disabled' })

  await page.setViewportSize({ width: 844, height: 390 })
  await page.evaluate(() => {
    for (const [edge, value] of Object.entries({ top: 13, right: 47, bottom: 21, left: 47 })) {
      document.documentElement.style.setProperty(`--safe-${edge}`, `${value}px`)
    }
  })
  await expect(frame.getByText('应用 iframe 页面已真实渲染')).toBeVisible()
  const landscape = (await page.locator('iframe').boundingBox())!
  const landscapeContainer = (await page.locator('.app-container.immersive').boundingBox())!
  expect(landscapeContainer.x).toBe(0)
  expect(landscapeContainer.y).toBe(0)
  expect(landscapeContainer.width).toBe(844)
  expect(landscapeContainer.height).toBe(390)
  expect(landscape.x).toBeGreaterThanOrEqual(47)
  expect(landscape.x + landscape.width).toBeLessThanOrEqual(844 - 47)
  expect(landscape.y).toBeGreaterThanOrEqual(13)
  expect(landscape.y + landscape.height).toBeLessThanOrEqual(390 - 21)
  await page.screenshot({ path: info.outputPath('iPhone-WebKit-应用横屏安全区.png'), animations: 'disabled' })
  expect(state.errors).toEqual([])
})

test('关闭 iframe 自身历史后，第一次返回回到宿主应用中心且不经过死条目', async ({ page }) => {
  const state = await mock(page)
  const app = {
    manifest: { id: 'ios-test', name: '历史测试应用', version: '1.0.0', description: '测试', contract: { major: 1, minor: 0 }, author: '测试', required_capabilities: [], open_with: { extensions: [], directories: false }, files: { read: true, write: false }, page: { entry: 'page/index.html' } },
    enabled: true, pinned: false, generation: 'generation-1', state_revision: 'state-1',
    package: { target: 'linux-arm64', sha256: 'b'.repeat(64), size: '1' }, installed_at: 1, updated_at: 1,
    scope: { revision: 'scope-1', scope: { mode: 'none' }, roots: [] }, backend: null,
  }
  const origin = 'http://127.0.0.1:4179'
  const asset = `/admin/apps/assets/ios-test/${'b'.repeat(64)}/page/index.html`
  await page.route('**/admin/api/app-center/v1/apps', (route) => route.fulfill({ json: { apps: [app], root_app: { app_id: null, revision: 'root-1' } } }))
  await page.route('**/admin/api/app-center/v1/catalog', (route) => route.fulfill({ json: { status: { state: 'disabled' }, result: { catalog: { entries: [] }, incompatible: [] } } }))
  await page.route('**/admin/api/app-center/v1/resource-limits', (route) => route.fulfill({ json: { memory_bytes: '0', cpu_millis: 0, memory_enforced: false, cpu_enforced: false } }))
  await page.route('**/admin/api/app-center/v1/apps/ios-test', (route) => route.fulfill({ json: app }))
  await page.route('**/admin/api/app-center/v1/apps/ios-test/launch', (route) => route.fulfill({ json: {
    frame_url: `${asset}?policy=abcdef0123456789`,
    bootstrap: { contract: { major: 1, minor: 0 }, app: { id: 'ios-test', name: app.manifest.name, version: '1.0.0', generation: 'generation-1' }, session_token: 'test-session', expires_at: 0, host_origin: origin, api_base: `${origin}/admin/api/apps/v1/self`, backend_base: null, ui_nonce: 'nonce-history', theme: 'light', launch: { action: 'browse' } },
  } }))
  await page.route('**/admin/apps/assets/**', (route) => route.fulfill({ contentType: 'text/html', body: `<!doctype html><html><head><meta charset="utf-8"></head><body><main>应用页面已打开</main><button id="close">关闭应用</button><script>
    const initialHistoryLength=history.length
    history.pushState({view:1},''); history.pushState({view:2},''); history.pushState({view:3},'')
    const send=(id,method,params)=>parent.postMessage({type:'request',channel:'tgdrive.ui.v1',nonce:'nonce-history',id,request:{method,params}},'*')
    document.querySelector('#close').onclick=()=>send('close-1','ui.close',undefined)
    addEventListener('message',event=>{const notice=event.data?.notice;if(notice?.event==='ui.before_close'){const extra=history.length-initialHistoryLength;if(extra<=0){send('saved-1','ui.closed',{close_id:notice.data.close_id});return}const finish=()=>send('saved-1','ui.closed',{close_id:notice.data.close_id});addEventListener('popstate',finish,{once:true});history.go(-extra)}})
  </script></body></html>` }))
  await page.route('**/admin/api/apps/v1/self/info', (route) => route.fulfill({ json: { session: 'ok' } }))
  await page.goto('/admin/files/')
  await page.getByRole('navigation', { name: '主导航' }).getByText('应用', { exact: true }).click()
  await expect(page.getByRole('button', { name: '打开 历史测试应用' })).toBeVisible()
  await page.getByRole('button', { name: '打开 历史测试应用' }).click()
  const frame = page.frameLocator('iframe[title="历史测试应用"]')
  await expect(frame.getByText('应用页面已打开')).toBeVisible()
  await frame.getByRole('button', { name: '关闭应用' }).click()
  await expect(page.getByRole('heading', { name: '应用中心' })).toBeVisible()
  await expect(page.locator('iframe')).toHaveCount(0)
  const closedPosition = await page.evaluate(() => (history.state as { position?: number } | null)?.position)
  if (typeof closedPosition !== 'number') throw new Error('关闭应用后的路由历史没有位置标记')
  await page.evaluate(() => history.back())
  await expect(page).toHaveURL(/\/admin\/apps$/)
  await expect.poll(() => page.evaluate(() => (history.state as { position?: number } | null)?.position)).toBe(closedPosition - 1)
  await page.evaluate(() => history.back())
  await expect(page).toHaveURL(/\/admin\/files\/$/)
  expect(state.errors).toEqual([])
})

test('应用内两层逐次返回，第三次正常离开应用', async ({ page }) => {
  await mock(page)
  const frame = await openBackTestApp(page), body = frame.locator('body')
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('2')
  await page.goBack()
  await expect.poll(() => body.getAttribute('data-depth')).toBe('1')
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('1')
  await expect(page.locator('iframe')).toHaveCount(1)
  await page.goBack()
  await expect.poll(() => body.getAttribute('data-depth')).toBe('0')
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('0')
  await expect(page.locator('iframe')).toHaveCount(1)
  await page.goBack()
  await expect(page.locator('iframe')).toHaveCount(0)
  await expect(page.getByRole('heading', { name: '应用中心' })).toBeVisible()
})

test('连续快速返回两次各关闭一层而不离开应用', async ({ page }) => {
  await mock(page)
  const frame = await openBackTestApp(page), body = frame.locator('body')
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('2')
  await page.evaluate(() => { history.back(); setTimeout(() => history.back(), 0) })
  await expect.poll(() => body.getAttribute('data-back-count')).toBe('2')
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('0')
  await expect(page.locator('iframe')).toHaveCount(1)
})

test('应用自行关闭一层后下一次返回直达宿主路由', async ({ page }) => {
  await mock(page)
  const frame = await openBackTestApp(page), body = frame.locator('body')
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('1')
  await frame.getByRole('button', { name: '关闭应用内层' }).click()
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('0')
  await page.goBack()
  await expect(page.locator('iframe')).toHaveCount(0)
  await expect(page.getByRole('heading', { name: '应用中心' })).toBeVisible()
})

test('宿主底部标签直接切换，返回时不经过应用残留层级', async ({ page }) => {
  await mock(page)
  const frame = await openBackTestApp(page)
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await expect.poll(() => frame.locator('body').getAttribute('data-reported-depth')).toBe('2')
  await page.getByRole('navigation', { name: '主导航' }).getByText('我的', { exact: true }).click()
  await expect(page).toHaveURL(/\/admin\/me$/)
  await expect(page.locator('iframe')).toHaveCount(0)
  await page.goBack()
  await expect(page).toHaveURL(/\/admin\/apps\/ios-back-test$/)
  await expect(page.frameLocator('iframe').getByText('返回应用已渲染')).toBeVisible()
  await expect.poll(() => page.frameLocator('iframe').locator('body').getAttribute('data-reported-depth')).toBe(null)
  await page.goBack()
  await expect(page.locator('iframe')).toHaveCount(0)
  await expect(page).toHaveURL(/\/admin\/apps$/)
})

test('应用层之上的宿主授权弹层先响应系统返回', async ({ page }) => {
  await mock(page)
  const frame = await openBackTestApp(page), body = frame.locator('body')
  await frame.getByRole('button', { name: '打开应用内层' }).click()
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('1')
  await frame.getByRole('button', { name: '打开宿主授权层' }).click()
  await expect(page.locator('.responsive-panel')).toBeVisible()
  await page.goBack()
  await expect(page.locator('.responsive-panel')).toBeHidden()
  await expect(page.locator('iframe')).toHaveCount(1)
  await expect.poll(() => body.getAttribute('data-back-count')).toBe('0')
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('1')
  await page.goBack()
  await expect.poll(() => body.getAttribute('data-back-count')).toBe('1')
  await expect.poll(() => body.getAttribute('data-reported-depth')).toBe('0')
})

test('从主屏幕固定入口重新打开时恢复上次文件目录与收藏视图', async ({ page }) => {
  const state = await mock(page)
  await page.addInitScript(() => localStorage.setItem('tgdrive.last-files-location', '/files/离开前目录?view=favorites'))
  await page.goto('/admin/files/')
  await expect.poll(() => page.evaluate(() => decodeURIComponent(location.pathname) + location.search)).toBe('/admin/files/离开前目录?view=favorites')
  await expect(page.locator('.result-card').first()).toContainText('测试文件1很长的名称.txt')
  expect(await page.evaluate(() => localStorage.getItem('tgdrive.last-files-location'))).toBe('/files/离开前目录?view=favorites')
  expect(state.errors).toEqual([])
})

test('嵌套弹层约束焦点，浏览器返回逐层关闭且保留当前路由', async ({ page }) => {
  const state = await mock(page)
  await page.goto('/admin/files/')
  await page.getByRole('navigation', { name: '主导航' }).getByText('我的', { exact: true }).click()
  const trigger = page.getByRole('button', { name: /分享管理/ })
  await trigger.click()
  const parent = page.getByRole('dialog', { name: '分享管理', exact: true })
  const remove = parent.getByRole('button', { name: '取消分享', exact: true })
  await remove.click()
  const child = page.getByRole('dialog', { name: '取消分享', exact: true })
  await expect(child).toBeVisible()
  await trigger.evaluate((element) => element.focus())
  await expect.poll(() => child.evaluate((element) => element.contains(document.activeElement))).toBe(true)
  for (let i = 0; i < 4; i++) {
    await page.keyboard.press('Tab')
    expect(await child.evaluate((element) => element.contains(document.activeElement))).toBe(true)
  }
  const historyLength = await page.evaluate(() => history.length)
  await page.goBack()
  await expect(child).not.toBeVisible()
  await expect(parent).toBeVisible()
  await expect(page).toHaveURL(/\/me$/)
  await expect.poll(() => parent.evaluate((element) => element.contains(document.activeElement))).toBe(true)
  expect(await page.evaluate(() => document.body.style.overflow)).toBe('hidden')
  await page.goBack()
  await expect(parent).not.toBeVisible()
  await expect(page).toHaveURL(/\/me$/)
  expect(await page.evaluate(() => document.body.style.overflow)).toBe('')
  expect(await page.evaluate(() => history.length)).toBe(historyLength)
  await page.goBack()
  await expect(page).toHaveURL(/\/admin\/files\/$/)
  expect(state.errors).toEqual([])
})

test('直接冷启动首屏打开的弹层可由系统返回手势关闭，而不离开独立页面', async ({ page }) => {
  const state = await mock(page)
  await page.addInitScript(() => Object.defineProperty(navigator, 'standalone', { configurable: true, value: true }))
  await page.goto('/admin/me')
  await page.getByRole('button', { name: /分享管理/ }).click()
  await expect(page.getByRole('dialog', { name: '分享管理', exact: true })).toBeVisible()
  const url = page.url()
  await page.goBack()
  await expect(page.getByRole('dialog', { name: '分享管理', exact: true })).not.toBeVisible()
  await expect(page).toHaveURL(url)
  expect(await page.evaluate(() => document.body.style.overflow)).toBe('')
  expect(state.errors).toEqual([])
})

test('模拟软键盘隐藏底栏并保持表单可见，输入法确认不误提交', async ({ page }) => {
  const state = await mock(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await page.addInitScript(() => {
    let height = innerHeight
    const viewport = window.visualViewport!
    Object.defineProperty(viewport, 'height', { get: () => height })
    Object.defineProperty(viewport, 'offsetTop', { get: () => 0 })
    ;(window as unknown as { setTestViewport: (value: number) => void }).setTestViewport = (value) => {
      height = value
      viewport.dispatchEvent(new Event('resize'))
    }
  })
  const visualHeight = (height: number) => page.evaluate((value) => {
    ;(window as unknown as { setTestViewport: (value: number) => void }).setTestViewport(value)
  }, height)
  let created = 0
  page.on('request', (request) => { if (new URL(request.url()).pathname === '/admin/api/fs/mkdir') created++ })
  await page.goto('/admin/files/')
  await visualHeight(480)
  await expect(page.locator('html')).not.toHaveClass(/keyboard-open/)
  await page.getByRole('button', { name: '搜索文件', exact: true }).click()
  const search = page.getByPlaceholder('搜索文件', { exact: true })
  await search.focus()
  await expect(page.locator('html')).toHaveClass(/keyboard-open/)
  await expect(page.getByRole('navigation', { name: '主导航' })).not.toBeVisible()
  await expect(search).toHaveCSS('font-size', '16px')
  const viewport = (await list(page).boundingBox())!
  expect(viewport.y + viewport.height).toBeLessThanOrEqual(481)
  await page.getByRole('button', { name: '上传或新建' }).click()
  await page.getByRole('button', { name: '新建文件夹', exact: true }).click()
  const prompt = page.getByRole('dialog', { name: '新建文件夹', exact: true })
  const input = prompt.getByRole('textbox')
  await input.fill('中文文件夹')
  await expect(page.locator('html')).toHaveClass(/keyboard-open/)
  const box = (await prompt.boundingBox())!
  expect(box.y).toBeGreaterThanOrEqual(0)
  expect(box.y + box.height).toBeLessThanOrEqual(481)
  await input.dispatchEvent('keydown', { key: 'Enter', code: 'Enter', isComposing: true, keyCode: 229 })
  await expect(prompt).toBeVisible()
  expect(created).toBe(0)
  await input.press('Enter')
  await expect(prompt).not.toBeVisible()
  await expect.poll(() => created).toBe(1)
  await visualHeight(844)
  await expect(page.getByRole('navigation', { name: '主导航' })).toBeVisible()
  await noOverflow(page)
  expect(state.errors).toEqual([])
})

test('注销立即关闭上传与确认弹层，重新登录不接收旧会话的迟到结果', async ({ page }) => {
  const state = await mock(page)
  let release!: () => void
  const pending = new Promise<void>((resolve) => { release = resolve })
  let started = false
  await page.route('**/admin/api/fs/instant', async (route) => {
    started = true
    await pending
    await route.fulfill({ json: { linked: true, pending: false, entry: entry(1) } }).catch(() => {})
  })
  try {
    await page.goto('/admin/files/注销前目录')
    await page.getByRole('button', { name: '上传或新建' }).click()
    const chooser = page.waitForEvent('filechooser')
    await page.getByRole('button', { name: '上传文件或照片' }).click()
    await (await chooser).setFiles({ name: '旧会话文件.txt', mimeType: 'text/plain', buffer: Buffer.from('旧会话') })
    await expect.poll(() => started).toBe(true)
    await page.keyboard.press('Escape')
    await page.getByRole('navigation').getByText('我的', { exact: true }).click()
    await page.getByRole('button', { name: /退出登录/ }).click()
    const dialog = page.getByRole('dialog', { name: '退出登录', exact: true })
    await dialog.getByRole('button', { name: '退出登录', exact: true }).click()
    await expect(page).toHaveURL(/\/admin\/login$/)
    await expect(page.getByRole('dialog')).not.toBeVisible()
    expect(await page.evaluate(() => document.body.style.overflow)).toBe('')
    release()
    await page.getByRole('textbox', { name: '用户名' }).fill('重新登录')
    await page.getByRole('textbox', { name: '密码' }).fill('测试密码')
    await page.getByRole('button', { name: '登录', exact: true }).click()
    await page.getByRole('navigation').getByText('传输', { exact: true }).click()
    await expect(page.locator('#transfers-panel')).toContainText('暂无上传任务')
    await expect(page.locator('#transfers-panel')).not.toContainText('旧会话文件.txt')
    expect(state.errors).toEqual([])
  } finally { release() }
})

test('管理接口 401 不被弹层阻挡，直接回到无滚动锁的登录页', async ({ page }) => {
  const state = await mock(page)
  await page.route('**/admin/api/shares/1', (route) => route.fulfill({ status: 401, json: { error: '会话已失效' } }))
  await page.goto('/admin/me')
  await page.getByRole('button', { name: /分享管理/ }).click()
  await page.getByRole('dialog', { name: '分享管理', exact: true }).getByRole('button', { name: '取消分享' }).click()
  await page.getByRole('dialog', { name: '取消分享', exact: true }).getByRole('button', { name: '取消分享' }).click()
  await expect(page).toHaveURL(/\/admin\/login$/)
  await expect(page.getByRole('dialog')).not.toBeVisible()
  expect(await page.evaluate(() => [document.body.style.overflow, document.documentElement.style.overflow])).toEqual(['', ''])
  expect(state.errors).toEqual([])
})

test('公开分享的错误提取码不跳登录，中文输入与窄屏目录卡片可用', async ({ page }) => {
  const state = await mock(page)
  let attempts = 0
  await page.route('**/admin/api/share/**', async (route) => {
    const path = new URL(route.request().url()).pathname
    if (path.endsWith('/authorize')) {
      attempts++
      return route.fulfill(route.request().postDataJSON().password === '正确提取码'
        ? { json: { expires_at: 0 } }
        : { status: 401, json: { error: '提取码错误' } })
    }
    if (path.endsWith('/list')) return route.fulfill({ json: { entries: [{ ...entry(1), name: '很长的分享文件名'.repeat(12) + '.txt' }] } })
    return route.fulfill({ json: { name: '手机公开分享', is_dir: true, need_password: true, downloads: 0 } })
  })
  await page.setViewportSize({ width: 320, height: 700 })
  await page.goto('/admin/s/mobile-test')
  await expect(page.getByRole('navigation')).not.toBeVisible()
  const input = page.getByPlaceholder('请输入提取码')
  await input.fill('错误提取码')
  await input.dispatchEvent('keydown', { key: 'Enter', code: 'Enter', isComposing: true, keyCode: 229 })
  expect(attempts).toBe(0)
  await page.getByRole('button', { name: '提取文件' }).click()
  await expect(page.getByText('提取码错误', { exact: true })).toBeVisible()
  await expect(page).toHaveURL(/\/s\/mobile-test$/)
  await input.fill('正确提取码')
  await input.press('Enter')
  await expect(page.locator('.management-card')).toBeVisible()
  await expect(page.getByRole('button', { name: '下载', exact: true })).toBeVisible()
  await noOverflow(page)
  expect(state.errors).toEqual([])
})

test('视频全屏能力缺失时提供可退出的页面沉浸，返回只退出顶层', async ({ page }) => {
  const state = await mock(page)
  await page.addInitScript(() => {
    Object.defineProperty(HTMLElement.prototype, 'requestFullscreen', { value: undefined, configurable: true })
    Object.defineProperty(HTMLVideoElement.prototype, 'webkitEnterFullscreen', { value: undefined, configurable: true })
  })
  await page.route('**/admin/api/fs/entries?**', (route) => {
    const url = new URL(route.request().url())
    return route.fulfill({ json: { path: url.searchParams.get('path'), entries: url.searchParams.get('kind') === 'dir' ? [] : [{ ...entry(1), name: '测试视频.mp4' }], total: 1, has_more: false, next_cursor: null } })
  })
  let mediaRequests = 0
  page.on('request', (request) => { if (request.url().includes('/admin/api/fs/download')) mediaRequests++ })
  await page.goto('/admin/files/')
  await page.locator('[data-entry-id="1"] .name-cell').click()
  const preview = page.getByRole('dialog', { name: '测试视频.mp4', exact: true })
  await expect(preview).toBeVisible()
  await expect(page.getByRole('button', { name: '点击播放', exact: true })).toBeVisible()
  expect(mediaRequests).toBe(0)
  await page.getByRole('button', { name: '全屏播放', exact: true }).click()
  await expect(page.locator('.vp-immersive')).toBeVisible()
  await expect(page.getByRole('button', { name: '退出全屏', exact: true })).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(page.locator('.vp-immersive')).not.toBeVisible()
  await expect(preview).toBeVisible()
  expect(await page.evaluate(() => document.body.style.overflow)).toBe('hidden')
  // 播放器快捷键不能截走按钮的原生空格激活，也不能因此启动下载。
  await page.getByRole('button', { name: '全屏播放', exact: true }).focus()
  await page.keyboard.press('Space')
  await expect(page.locator('.vp-immersive')).toBeVisible()
  await page.getByRole('button', { name: '退出全屏', exact: true }).click()
  await expect(page.locator('.vp-immersive')).not.toBeVisible()
  await page.keyboard.press('Escape')
  await expect(preview).not.toBeVisible()
  expect(await page.evaluate(() => document.body.style.overflow)).toBe('')
  expect(mediaRequests).toBe(0)
  expect(state.errors).toEqual([])
})

test('注销请求失败时保留当前页面并明确提示，不假装已退出', async ({ page }) => {
  const state = await mock(page)
  await page.route('**/admin/api/auth/logout', (route) => route.fulfill({ status: 503, json: { error: '服务暂时不可用' } }))
  await page.goto('/admin/me')
  await page.getByRole('button', { name: /退出登录/ }).click()
  await page.getByRole('dialog', { name: '退出登录', exact: true }).getByRole('button', { name: '退出登录', exact: true }).click()
  await expect(page.getByText('退出登录失败：服务暂时不可用', { exact: true })).toBeVisible()
  await expect(page).toHaveURL(/\/me$/)
  await expect(page.getByRole('navigation', { name: '主导航' })).toBeVisible()
  expect(state.errors).toEqual([])
})
