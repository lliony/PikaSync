"""使用本机 Chrome 验证嵌入网页的配对、前台收发与重复跳过。"""
import os
from pathlib import Path
from zipfile import ZipFile
from playwright.sync_api import sync_playwright


def any_file(page):
    root = Path(os.environ["TEST_ROOT"])
    page.get_by_label("6 位连接口令").fill(os.environ["TEST_PIN"])
    page.get_by_label("设备名（可选）").fill("平板电脑")
    page.get_by_role("button", name="连接", exact=True).click()
    page.get_by_text("已连接", exact=True).wait_for()
    picker = page.locator("input[type=file]")
    assert picker.count() == 1 and picker.get_attribute("accept") is None
    assert page.evaluate("localStorage.deviceName") == "平板电脑"
    keys, cancelled, chunks, original = [], [], [], []

    def inspect(request):
        if request.method == "DELETE":
            cancelled.append(request.url.rsplit("/", 1)[1])
        if request.url.endswith("/original"):
            original.append(request.url)

    def lose_first(route):
        keys.append(route.request.headers["x-batch-key"])
        if len(keys) in (1, 3):
            assert route.fetch().ok
            route.fulfill(status=503, body="建批回执丢失")
        else:
            route.continue_()

    def lose_complete(route):
        assert route.fetch().ok
        route.fulfill(status=503, body="完成回执丢失")

    def interrupt(route):
        chunks.append(route.request.url)
        if chunks[-1].endswith("/1") and chunks.count(chunks[-1]) == 1:
            route.fulfill(status=400, body="模拟断点")
        else:
            route.continue_()

    page.on("request", inspect)
    page.route("**/transfers", lose_first)
    page.route("**/transfers/*/complete", lose_complete)
    page.route("**/chunks/*", interrupt)
    data = b"hello" + bytes(4194304)
    files = [{"name": name, "mimeType": "application/octet-stream", "buffer": data}
             for name in ["Makefile", "report.bin"]]
    retry = page.get_by_role("button", name="重试发送", exact=True)
    picker.set_input_files(files)
    page.get_by_text("建批回执丢失").wait_for()
    retry.click()
    page.get_by_text("模拟断点").wait_for()
    page.unroute("**/chunks/*", interrupt)
    retry.click()
    page.get_by_text("完成回执丢失").wait_for()
    page.route("**/transfers/*", lambda route: route.fulfill(status=500, body="查询暂时失败"), times=1)
    retry.click()
    page.get_by_text("查询暂时失败").wait_for()
    retry.click()
    page.get_by_text("发送完成 · 新增 2 个文件", exact=True).wait_for()
    assert len(keys) == 2 and keys[0] == keys[1]
    assert len([u for u in chunks if u.endswith("/0")]) == 2
    for f in files:
        assert (root / f["name"]).read_bytes() == data
    assert not list(root.glob("* (1)*"))

    page.locator("section").last.evaluate("""el => {
        const dt = new DataTransfer()
        dt.items.add(new File(['drop'], 'drag.txt'))
        el.dispatchEvent(new DragEvent('drop', {dataTransfer: dt, bubbles: true}))
    }""")
    page.get_by_text("建批回执丢失").wait_for()
    page.get_by_role("button", name="清除").click()
    page.get_by_text("已连接", exact=True).wait_for()
    assert cancelled == [keys[2]] and keys[2] != keys[0]
    assert not (root / "drag.txt").exists()

    page.get_by_text("接收文件", exact=True).click()
    page.get_by_text("等待电脑共享文件").wait_for()
    (root / "publish").touch()
    page.get_by_text("docs/提示词.txt", exact=True).wait_for()
    page.get_by_text("large.jpg", exact=True).wait_for()
    page.get_by_role("button", name="JPG", exact=True).click()
    page.get_by_text("原图超过 16 MB，请直接下载").wait_for()
    tickets = []

    def count_ticket(route):
        tickets.append(route.request.url)
        route.continue_()

    def stub_download(route):
        route.fulfill(status=200, headers={"content-type": "application/octet-stream"}, body=b"ok")

    page.route("**/api/v1/shares/current/ticket/*", count_ticket)
    page.route("**/ticket/*", lambda route: route.fulfill(status=429), times=1)
    page.route("**/api/v1/download/*", stub_download)
    page.get_by_role("button", name="全选", exact=True).click()
    pack = page.get_by_role("button", name="打包下载 ZIP")
    pack.wait_for()
    assert pack.is_disabled()
    page.get_by_text("请减少选择或逐个下载", exact=False).wait_for()
    page.get_by_text("逐个下载 · 3", exact=True).click()
    page.get_by_text("稍后自动继续", exact=False).wait_for()
    page.get_by_text("已请求下载 3 个文件，请在浏览器中核对").wait_for()
    assert len(tickets) == 1 and len(original) == 2
    page.unroute("**/api/v1/shares/current/ticket/*", count_ticket)
    page.unroute("**/api/v1/download/*", stub_download)
    page.get_by_role("button", name="取消全选", exact=True).click()
    first = page.locator("article").filter(has_text="docs/提示词.txt")
    page.route("**/files/*/original", lambda route: route.fulfill(status=403), times=1)
    first.locator("button.dl").click()
    page.get_by_text("文件列表已更新").wait_for()
    assert page.evaluate("!!sessionStorage.token")
    page.route("**/files/*/original", lambda route: route.fulfill(status=400, body="源文件不可用或已更改"), times=1)
    first.locator("button.dl").click()
    page.get_by_text("源文件不可用或已更改").wait_for()
    with page.expect_download() as result:
        first.locator("button.dl").click()
    assert result.value.path().read_bytes() == b"hello"
    assert result.value.suggested_filename == "提示词.txt"
    with page.expect_download() as retry:
        page.get_by_role("link", name="再次保存").click()
    assert retry.value.path().read_bytes() == b"hello"
    page.get_by_label("docs/提示词.txt", exact=True).check()
    assert pack.count() == 0
    page.get_by_label("src/Makefile", exact=True).check()
    downloads = []
    page.on("download", lambda d: downloads.append(d))

    def delay_next_save():
        page.evaluate("""() => {
            const click = HTMLAnchorElement.prototype.click;
            HTMLAnchorElement.prototype.click = function () {
                HTMLAnchorElement.prototype.click = click;
                window.delayedSave = this;
            };
        }""")

    def download_pair(second_name, second_bytes):
        downloads.clear()
        with page.expect_download(predicate=lambda d: d.suggested_filename == second_name):
            page.get_by_text("逐个下载 · 2", exact=True).click()
        page.get_by_text("已请求下载 2 个文件，请在浏览器中核对").wait_for()
        assert [d.suggested_filename for d in downloads] == ["提示词.txt", second_name]
        assert [d.path().read_bytes() for d in downloads] == [b"hello", second_bytes]

    page.get_by_text("浏览器可能逐个要求确认", exact=False).wait_for()
    page.route("**/files/*/original", lambda r: r.fulfill(status=503), times=1)
    pack.click()
    page.get_by_text("打包失败，请重试", exact=False).wait_for()
    assert not downloads
    with page.expect_download() as zipped:
        pack.click()
    assert zipped.value.suggested_filename == "PikaSync.zip"
    with ZipFile(zipped.value.path()) as archive:
        assert archive.namelist() == ["docs/提示词.txt", "src/Makefile"]
        assert archive.read("docs/提示词.txt") == b"hello"
        assert archive.read("src/Makefile") == b"test"
    assert len(downloads) == 1
    # 切换页面不能让仍在等待浏览器确认的压缩包失效。
    delay_next_save()
    pack.click()
    page.get_by_role("link", name="再次保存").wait_for()
    page.get_by_text("发送文件", exact=True).click()
    page.get_by_role("link", name="再次保存").wait_for(state="detached")
    with page.expect_download() as delayed_zip:
        page.evaluate("delayedSave.click()")
    with ZipFile(delayed_zip.value.path()) as archive:
        assert archive.read("src/Makefile") == b"test"
    page.get_by_text("接收文件", exact=True).click()
    download_pair("Makefile", b"test")
    # 模拟浏览器暂缓第一个保存请求，用户稍后才确认。
    delay_next_save()
    downloads.clear()
    with page.expect_download() as second:
        page.get_by_text("逐个下载 · 2", exact=True).click()
    assert second.value.suggested_filename == "Makefile"
    assert first.get_by_text("待核对", exact=True).count() == 1
    with page.expect_download() as delayed:
        page.evaluate("() => new Promise(resolve => setTimeout(() => { delayedSave.click(); resolve() }, 1800))")
    assert delayed.value.path().read_bytes() == b"hello"
    downloads.clear()
    with page.expect_download() as retry:
        first.get_by_text("补下载", exact=True).click()
    assert retry.value.path().read_bytes() == b"hello" and len(downloads) == 1
    page.route("**/files/*/original", lambda route: route.fulfill(status=503), times=1)
    with page.expect_download() as remaining:
        page.get_by_text("逐个下载 · 2", exact=True).click()
    assert remaining.value.suggested_filename == "Makefile"
    first.get_by_text("未发起", exact=True).wait_for()
    with page.expect_download() as retry:
        first.get_by_text("补下载", exact=True).click()
    assert retry.value.path().read_bytes() == b"hello"
    original.clear()
    (root / "replace").touch()
    photo = page.locator("article").filter(has_text="src/changed.jpg")
    photo.get_by_text("点按预览").wait_for()
    assert not original
    photo.locator("button.thumb").click()
    photo.locator("dialog img").wait_for()
    photo.get_by_text("关闭").click()
    photo.locator("button.thumb img").wait_for()
    page.get_by_text("下载所选 · 0", exact=True).wait_for()
    reads = []
    page.on("response", lambda r: reads.append(r.status) if
            "/download/" in r.url or r.url.endswith("/original") else None)
    with page.expect_download() as result:
        photo.locator("button.dl").click()
    assert result.value.path().read_bytes() == b"new"
    assert reads == [304], reads
    page.get_by_label("docs/提示词.txt", exact=True).check()
    page.get_by_label("src/changed.jpg", exact=True).check()
    download_pair("changed.jpg", b"new")
    assert reads[0] == 304 and sorted(reads[1:]) == [200, 304], reads
    (root / "src/changed.jpg").write_bytes(b"upd")
    with page.expect_download() as result:
        photo.locator("button.dl").click()
    assert result.value.path().read_bytes() == b"upd"
    (root / "disconnect").touch()
    page.get_by_text("连接已断开", exact=True).wait_for()
    page.get_by_label("6 位连接口令").wait_for()
    assert not page.evaluate("sessionStorage.token")
    assert page.locator("article").count() == 0


def batch_limits(page):
    # 模拟浏览器暂缓所有保存请求，不在本机创建数百个下载。
    page.add_init_script("""
        sessionStorage.token = 'test';
        const mode = sessionStorage.scenario;
        const large = mode === 'retry';
        const count = large ? 1 : mode === 'zip' ? 2 : mode === 'withdraw' ? 259 : 257;
        window.saves = [];
        window.originals = 0;
        window.tickets = 0;
        window.readSave = fetch.bind(window);
        HTMLAnchorElement.prototype.click = function() { saves.push(this.href); };
        window.fetch = async (path, init) => {
            if (window.checkFailure && path.endsWith('/status')) {
                if (window.checkFailure === 'offline') throw new TypeError('连接中断');
                return new Response('服务暂不可用', {status:503});
            }
            const length = window.withdrawn ? 0 : count;
            if (path.endsWith('/current')) return Response.json(Array.from({length},
                (_, i) => ({name:i+'.txt', id:'k'+i, size:large ? 17<<20 : 1, thumb:false})));
            if (path.includes('/ticket/')) return Response.json(String(++tickets));
            if (path.endsWith('/original')) {
                originals++;
                if (mode === 'zip' && originals === count) window.replaced = true;
                if (!large) return new Response('a', {headers:{'content-length':'1'}});
                if (originals === 1) return new Promise((_, reject) =>
                    init.signal.addEventListener('abort', () => reject(init.signal.reason), {once:true}));
                return new Response(new Uint8Array(17<<20), {headers:{'content-length':String(17<<20)}});
            }
            return Response.json({policy:'any', approved:true, download:true, count:length,
                shares_version:window.withdrawn || window.replaced ? 2 : 1});
        };
    """)
    page.set_viewport_size({"width": 320, "height": 760})
    page.reload()
    page.get_by_text("全选", exact=True).click()
    assert page.locator("article").count() == 48
    page.get_by_text("下一页", exact=True).click()
    page.get_by_text("2 / 6 页").wait_for()
    page.get_by_text("逐个下载 · 257").click()
    page.get_by_text("已核对，继续").wait_for()
    assert page.evaluate("saves.length") == 256
    assert page.evaluate("readSave(saves[0]).then(r => r.text())") == "a"
    page.get_by_text("已核对，继续").click()
    page.get_by_text("已请求下载 257 个文件", exact=False).wait_for()
    assert page.evaluate("saves.length") == 257
    withdrawn_batch(page, immediate=False)
    withdrawn_batch(page, immediate=True)
    for failure in ('offline', '503'):
        failed_resume(page, failure)
    replaced_zip(page)
    cancelled_retry(page)


def withdrawn_batch(page, immediate):
    page.evaluate("sessionStorage.scenario = 'withdraw'")
    page.reload()
    page.get_by_text("全选", exact=True).click()
    page.get_by_text("逐个下载 · 259").click()
    resume = page.get_by_text("已核对，继续")
    resume.wait_for()
    assert page.evaluate("[originals, saves.length]") == [259, 256]
    if immediate:
        # 在同一事件里撤回并继续，确保不依赖两秒一次的轮询。
        resume.evaluate("button => { window.withdrawn = true; button.click(); }")
    else:
        page.evaluate("window.withdrawn = true")
        page.get_by_text("等待电脑共享文件").wait_for()
    page.get_by_text("共享已变更，本次接收已停止").wait_for()
    page.get_by_text("取消", exact=True).wait_for(state="detached")
    assert page.evaluate("saves.length") == 256
    assert not resume.is_visible()
    assert page.locator("article").count() == 0


def failed_resume(page, failure):
    page.evaluate("sessionStorage.scenario = 'withdraw'")
    page.reload()
    page.get_by_text("全选", exact=True).click()
    page.get_by_text("逐个下载 · 259").click()
    resume = page.get_by_text("已核对，继续")
    resume.wait_for()
    assert page.evaluate("[originals, saves.length]") == [259, 256]
    resume.evaluate("(button, failure) => { window.checkFailure = failure; button.click(); }", failure)
    page.get_by_text("取消", exact=True).wait_for(state="detached")
    assert page.evaluate("saves.length") == 256
    page.get_by_text("无法核对共享状态，本次接收已停止，请重试").wait_for()


def replaced_zip(page):
    # 共享数量不变，仅版本变化，打包完成也不能发起旧 ZIP 的保存。
    page.evaluate("sessionStorage.scenario = 'zip'")
    page.reload()
    page.get_by_text("全选", exact=True).click()
    page.get_by_text("打包下载 ZIP", exact=True).click()
    page.get_by_text("共享已变更，本次接收已停止").wait_for()
    assert page.evaluate("[originals, saves.length]") == [2, 0]


def cancelled_retry(page):
    page.evaluate("sessionStorage.scenario = 'retry'")
    page.reload()
    page.locator("button.dl").click()
    retry = page.get_by_text("补下载", exact=True)
    retry.click()
    page.wait_for_function("originals === 1")
    page.get_by_text("取消", exact=True).click()
    page.wait_for_function("!document.querySelector('button.dl').disabled")
    assert retry.is_visible()
    page.get_by_text("待核对", exact=True).wait_for()
    retry.click()
    page.get_by_text("再次保存", exact=True).wait_for()
    assert page.evaluate("[tickets, originals, saves.length, saves[1].startsWith('blob:')]") == [1, 2, 2, True]


with sync_playwright() as pw:
    browser = pw.chromium.launch(channel="chrome", headless=True)
    page = browser.new_page(viewport={"width": 390, "height": 844})
    page.set_default_timeout(8000)
    page.on("pageerror", lambda e: print(e, flush=True))
    page.goto(os.environ["TEST_URL"])
    if os.environ.get("TEST_PIN"):
        any_file(page)
        batch_limits(page)
        browser.close()
        raise SystemExit(0)
    photo = {"name": "sample.jpg", "mimeType": "image/jpeg",
             "buffer": b"\xff\xd8\xff\xe0" + bytes(4194304) + b"\xff\xd9"}
    for expected in [
        "发送完成 · 新增 1 个文件",
        "发送完成 · 新增 0 个文件（跳过 1 个已存在）",
    ]:
        page.locator("input[type=file]").first.set_input_files(photo)
        page.get_by_role("button", name="发送照片", exact=True).click()
        page.get_by_text(expected, exact=True).wait_for()
    retry_photo = {
        "name": "retry.jpg",
        "mimeType": "image/jpeg",
        "buffer": b"\xff\xd8\xff\xe0retry\xff\xd9",
    }
    fail_once = {"hit": False}

    def fail_complete(route):
        if not fail_once["hit"]:
            fail_once["hit"] = True
            route.fulfill(status=500, body="模拟网络中断")
        else:
            route.continue_()

    page.route("**/api/v1/transfers/*/complete", fail_complete)
    page.locator("input[type=file]").first.set_input_files(retry_photo)
    page.get_by_role("button", name="发送照片", exact=True).click()
    page.get_by_text("模拟网络中断").wait_for()
    page.get_by_role("button", name="重试发送", exact=True).click()
    page.get_by_text("发送完成 · 新增 1 个文件", exact=True).wait_for()
    page.unroute("**/api/v1/transfers/*/complete", fail_complete)
    page.reload()
    page.get_by_text("接收照片").click()
    with page.expect_download() as result:
        page.get_by_role("button", name="下载", exact=True).click()
    assert result.value.path().read_bytes() == b"\xff\xd8\xffabc"
    browser.close()
