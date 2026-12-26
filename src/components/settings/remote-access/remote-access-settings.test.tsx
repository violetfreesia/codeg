import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { NextIntlClientProvider } from "next-intl"
import { beforeEach, describe, expect, it, vi } from "vitest"

import type { WebServerInfo, WebServiceConfig } from "@/lib/api"
import { srnRegionStatus } from "@/lib/remote-access/testing"
import type {
  DirectDevice,
  RelayDevice,
  RelayLinkStatus,
  RelayStatus,
} from "@/lib/remote-access/types"

const api = vi.hoisted(() => ({
  getWebServerStatus: vi.fn<() => Promise<WebServerInfo | null>>(),
  getWebServiceConfig: vi.fn<() => Promise<WebServiceConfig>>(),
  updateWebServiceConfig: vi.fn(async (c: WebServiceConfig) => c),
  startWebServer: vi.fn<(p?: unknown) => Promise<WebServerInfo>>(),
  stopWebServer: vi.fn<() => Promise<void>>(),
  probeWebServicePort: vi.fn(async () => ({ port: 3080, state: "free" })),
  getSrnInstanceAccount: vi.fn(async () => ({ status: "signedOut" })),
}))
vi.mock("@/lib/api", () => ({
  ...api,
  DEFAULT_WEB_SERVICE_HOST: "0.0.0.0",
  WEB_SERVICE_HOSTS: ["0.0.0.0", "127.0.0.1"],
  WEB_SERVICE_STATUS_CHANGED_EVENT: "web-service://status-changed",
}))

// Unanswered calls resolve to `undefined`, which the page only awaits.
const relayApi = vi.hoisted(() => ({
  setRelaySrnEnabled: vi.fn<(enabled: boolean) => Promise<unknown>>(),
  setRelayUseProxy: vi.fn<(enabled: boolean) => Promise<unknown>>(),
  addOwnRelay: vi.fn<(p: { link: string }) => Promise<unknown>>(),
  updateOwnRelay: vi.fn<(p: unknown) => Promise<unknown>>(),
  removeOwnRelay: vi.fn<(id: string) => Promise<void>>(),
  resetRelayIdentity: vi.fn<() => Promise<unknown>>(),
  renameRelayDevice: vi.fn<(id: number, name: string) => Promise<unknown>>(),
  removeRelayDevice: vi.fn<(id: number) => Promise<void>>(),
  setSrnRegion: vi.fn<(regionId: string) => Promise<unknown>>(),
  refreshSrnRegions: vi.fn<() => Promise<unknown>>(),
  measureSrnRegions: vi.fn<() => Promise<unknown>>(),
  getSrnAccountAutoApprove: vi.fn<() => Promise<boolean>>(),
  setSrnAccountAutoApprove: vi.fn<(enabled: boolean) => Promise<boolean>>(),
  removeDirectDevice: vi.fn<(id: number) => Promise<void>>(),
  removeAllDirectDevices: vi.fn<() => Promise<unknown>>(),
}))
vi.mock("@/lib/remote-access/api", () => relayApi)

const signIn = vi.hoisted(() => ({
  startInstanceSignIn: vi.fn(async () => null),
  reopenInstanceSignIn: vi.fn(async () => null),
  openInstanceConsole: vi.fn(async () => {}),
}))
vi.mock("@/lib/srn-account/instance", () => signIn)

const env = vi.hoisted(() => ({
  desktop: true,
  ui: true,
  embedded: false,
  relayStatus: undefined as RelayStatus | null | undefined,
  devices: [] as RelayDevice[],
  directDevices: [] as DirectDevice[] | null | undefined,
  clients: 0 as number | undefined,
  refreshRelay: vi.fn(async () => {}),
  refreshDevices: vi.fn(async () => {}),
  refreshDirectDevices: vi.fn(async () => {}),
}))
vi.mock("@/lib/remote-access/use-remote-access", () => ({
  REMOTE_ACCESS_REQUEST_TTL_MS: 5 * 60_000,
  hasRemoteAccessUi: () => env.ui,
  useRelayStatus: () => ({
    status: env.relayStatus,
    refresh: env.refreshRelay,
  }),
  useRelayDevices: () => ({
    devices: env.devices,
    refresh: env.refreshDevices,
  }),
  useDirectDevices: () => ({
    devices: env.directDevices,
    refresh: env.refreshDirectDevices,
  }),
  useDirectAccessClients: () => env.clients,
}))
vi.mock("@/lib/relay/embedded", () => ({
  isRelayEmbedded: () => env.embedded,
  isReachedThroughRelay: () => env.embedded,
}))
vi.mock("@/lib/transport", () => ({
  isDesktop: () => env.desktop,
}))
vi.mock("@/components/remote-access/connect-device-dialog", () => ({
  ConnectDeviceDialog(props: { open: boolean; defaultTab?: string }) {
    if (!props.open) return null
    return <div data-testid="connect-dialog" data-tab={props.defaultTab} />
  },
}))

const handlers = new Map<string, (p: unknown) => void>()
vi.mock("@/lib/platform", () => ({
  openUrl: vi.fn(),
  subscribe: vi.fn((event: string, handler: (p: unknown) => void) => {
    handlers.set(event, handler)
    return Promise.resolve(() => {})
  }),
}))
const push = vi.hoisted(() => vi.fn())
vi.mock("next/navigation", () => ({
  useRouter: () => ({ push }),
}))
const toast = vi.hoisted(() => ({ error: vi.fn(), success: vi.fn() }))
vi.mock("sonner", () => ({ toast }))

import { RemoteAccessSettings } from "./remote-access-settings"
import enMessages from "@/i18n/messages/en.json"

function info(overrides: Partial<WebServerInfo> = {}): WebServerInfo {
  return {
    port: 3080,
    token: "secret",
    addresses: ["http://127.0.0.1:3080", "http://192.168.1.10:3080"],
    bindHost: "0.0.0.0",
    ...overrides,
  }
}

function config(overrides: Partial<WebServiceConfig> = {}): WebServiceConfig {
  return {
    token: "secret",
    port: 3080,
    autoStart: false,
    host: null,
    ...overrides,
  }
}

function srnLink(overrides: Partial<RelayLinkStatus> = {}): RelayLinkStatus {
  return {
    id: "srn",
    kind: "srn",
    name: "SpaceRing",
    url: null,
    enabled: false,
    state: "off",
    error: null,
    limits: null,
    tier: null,
    region: null,
    shell: true,
    ...overrides,
  }
}

function ownLink(overrides: Partial<RelayLinkStatus> = {}): RelayLinkStatus {
  return {
    id: "own-1",
    kind: "own",
    name: "Home relay",
    url: "https://relay.example.com",
    enabled: true,
    state: "online",
    error: null,
    limits: { hosts: 0, devices: 64, conns: 0, bps: 0 },
    tier: null,
    region: null,
    shell: true,
    ...overrides,
  }
}

function relay(overrides: Partial<RelayStatus> = {}): RelayStatus {
  return {
    enabled: true,
    hostId: "abcdefghijklmnopqrstuvwxyz",
    srn: { signedIn: true, needsScope: false, displayName: "xggz" },
    links: [srnLink()],
    maxOwnRelays: 5,
    useProxy: true,
    clockSkewSecs: null,
    onlineDevices: 0,
    pairing: null,
    srnRegion: srnRegionStatus(),
    ...overrides,
  }
}

function page() {
  return (
    <NextIntlClientProvider locale="en" messages={enMessages}>
      <RemoteAccessSettings />
    </NextIntlClientProvider>
  )
}

function mount() {
  return render(page())
}

/** The status card at the top. */
function statusCard() {
  return screen.getByRole("region", { name: "Remote access status" })
}

/** Opens a row's details (its chevron). */
function expand(name: string) {
  fireEvent.click(screen.getByRole("button", { name }))
}

/** Waits until direct access's status is known (its switch usable). */
async function directKnown() {
  await waitFor(() =>
    expect(
      screen.getByRole("switch", { name: "Direct access" })
    ).not.toBeDisabled()
  )
}

beforeEach(() => {
  vi.clearAllMocks()
  handlers.clear()
  localStorage.clear()
  env.desktop = true
  env.ui = true
  env.embedded = false
  env.relayStatus = relay({ enabled: false })
  env.devices = []
  env.directDevices = []
  env.clients = 0
  api.getWebServerStatus.mockResolvedValue(null)
  api.getWebServiceConfig.mockResolvedValue(config())
  api.startWebServer.mockResolvedValue(info())
  api.stopWebServer.mockResolvedValue(undefined)
  api.probeWebServicePort.mockResolvedValue({ port: 3080, state: "free" })
  relayApi.getSrnAccountAutoApprove.mockResolvedValue(false)
})

describe("RemoteAccessSettings — status card", () => {
  it("with nothing on, offers direct access and no SpaceRing relay", async () => {
    mount()
    await directKnown()

    const card = statusCard()
    expect(card).toHaveTextContent("Remote access isn't on yet")
    expect(card).not.toHaveTextContent(/SpaceRing/)
    expect(screen.queryByText(/SpaceRing|Sign in/)).toBeNull()
    expect(
      within(card).queryByRole("button", { name: "Add device" })
    ).not.toBeInTheDocument()
    // The custom-server relay is added from the methods list below.
    expect(
      screen.getByRole("button", { name: "Add self-hosted relay" })
    ).toBeInTheDocument()

    fireEvent.click(
      within(card).getByRole("button", { name: "Use direct access" })
    )
    const dialog = await screen.findByRole("alertdialog")
    fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }))
    await waitFor(() => expect(api.startWebServer).toHaveBeenCalled())
  })

  it("online through a self-hosted relay, says through what and how many devices", async () => {
    env.relayStatus = relay({
      // SpaceRing online too: hidden, so it is not named as a way in.
      links: [srnLink({ enabled: true, state: "online" }), ownLink()],
      onlineDevices: 1,
    })
    mount()
    await directKnown()

    const card = statusCard()
    expect(card).toHaveTextContent("Reachable from any network")
    expect(card).toHaveTextContent("Through Home relay · 1 device in use")
    expect(screen.queryByText(/SpaceRing/)).toBeNull()
    fireEvent.click(within(card).getByRole("button", { name: "Add device" }))
    expect(screen.getByTestId("connect-dialog")).toHaveAttribute(
      "data-tab",
      "relay"
    )
  })

  it("on direct access only, offers no SpaceRing relay next to Add device", async () => {
    api.getWebServerStatus.mockResolvedValue(info())
    env.clients = 2
    mount()
    await waitFor(() =>
      expect(statusCard()).toHaveTextContent(
        "Only reachable through direct access"
      )
    )
    expect(statusCard()).toHaveTextContent("2 devices in use")
    expect(screen.queryByText(/SpaceRing/)).toBeNull()
    fireEvent.click(
      within(statusCard()).getByRole("button", { name: "Add device" })
    )
    expect(screen.getByTestId("connect-dialog")).toHaveAttribute(
      "data-tab",
      "direct"
    )
  })

  it("a SpaceRing sign-in that lapsed is not shown at all", async () => {
    env.relayStatus = relay({
      srn: { signedIn: false, needsScope: false, displayName: null },
      links: [srnLink({ enabled: true, state: "error" })],
    })
    mount()
    await directKnown()

    expect(statusCard()).toHaveTextContent("Remote access isn't on yet")
    expect(screen.queryByText(/SpaceRing|Sign in/)).toBeNull()
    expect(
      screen.queryByRole("switch", { name: "SpaceRing relay" })
    ).not.toBeInTheDocument()
    expect(signIn.startInstanceSignIn).not.toHaveBeenCalled()
  })
})

describe("RemoteAccessSettings — relays", () => {
  it("has no SpaceRing relay row, only self-hosted relays", () => {
    env.relayStatus = relay({
      srn: { signedIn: false, needsScope: false, displayName: null },
      links: [srnLink({ enabled: true, state: "online" }), ownLink()],
    })
    mount()

    expect(screen.queryByText(/SpaceRing|Sign in/)).toBeNull()
    expect(
      screen.queryByRole("switch", { name: "SpaceRing relay" })
    ).not.toBeInTheDocument()
    expect(screen.getByRole("switch", { name: "Use Home relay" })).toBeChecked()
    expect(relayApi.measureSrnRegions).not.toHaveBeenCalled()
  })

  it("switches whether relays are reached through the network proxy", async () => {
    relayApi.setRelayUseProxy.mockResolvedValue(
      relay({ enabled: false, useProxy: false })
    )
    mount()

    const toggle = screen.getByRole("switch", {
      name: "Reach relays through the network proxy",
    })
    expect(toggle).toBeChecked()
    fireEvent.click(toggle)
    await waitFor(() =>
      expect(relayApi.setRelayUseProxy).toHaveBeenCalledWith(false)
    )
    await waitFor(() => expect(env.refreshRelay).toHaveBeenCalled())
    await waitFor(() => expect(toggle).not.toBeDisabled())
  })

  it("says in words why a self-hosted relay was not added", async () => {
    relayApi.addOwnRelay.mockRejectedValue({
      code: "invalid_input",
      message: "relay rejected the key",
      detail: "key_rejected",
    })
    mount()

    fireEvent.click(
      screen.getByRole("button", { name: "Add self-hosted relay" })
    )
    fireEvent.change(screen.getByLabelText("Paste the relay link"), {
      target: { value: "https://relay.example.org/#key=crk_x" },
    })
    fireEvent.click(screen.getByRole("button", { name: "Check and add" }))

    expect(
      await screen.findByText(
        "The relay rejected the access key. Copy the link it printed again."
      )
    ).toBeInTheDocument()
    expect(relayApi.addOwnRelay).toHaveBeenCalledWith({
      link: "https://relay.example.org/#key=crk_x",
    })
  })

  /** A browser signed in as a device confirms with the access token. */
  it("adds a self-hosted relay after confirming with the access token", async () => {
    relayApi.addOwnRelay
      .mockRejectedValueOnce({
        code: "permission_denied",
        message: "This takes the shared access token",
        detail: "shared_token_required",
      })
      .mockResolvedValueOnce({ name: "Home relay" })
    mount()

    fireEvent.click(
      screen.getByRole("button", { name: "Add self-hosted relay" })
    )
    fireEvent.change(screen.getByLabelText("Paste the relay link"), {
      target: { value: "https://relay.example.org/#key=crk_x" },
    })
    fireEvent.click(screen.getByRole("button", { name: "Check and add" }))

    const dialog = await screen.findByRole("dialog")
    expect(dialog).toHaveTextContent(
      enMessages.RemoteAccess.sharedToken.description
    )
    fireEvent.change(
      within(dialog).getByLabelText(enMessages.RemoteAccess.sharedToken.label),
      { target: { value: "shared-secret" } }
    )
    fireEvent.click(
      within(dialog).getByRole("button", {
        name: enMessages.RemoteAccess.sharedToken.confirm,
      })
    )
    await waitFor(() =>
      expect(relayApi.addOwnRelay).toHaveBeenLastCalledWith(
        { link: "https://relay.example.org/#key=crk_x" },
        { authToken: "shared-secret" }
      )
    )
    expect(relayApi.addOwnRelay).toHaveBeenCalledTimes(2)
  })

  it("can't add a self-hosted relay past the limit", () => {
    env.relayStatus = relay({
      links: [srnLink(), ownLink()],
      maxOwnRelays: 1,
    })
    mount()
    expect(
      screen.getByRole("button", { name: "Add self-hosted relay" })
    ).toBeDisabled()
  })

  it("lists each self-hosted relay on its own row, with its problem", () => {
    env.relayStatus = relay({
      links: [
        srnLink({ enabled: true, state: "online" }),
        ownLink(),
        ownLink({
          id: "own-2",
          name: "Office relay",
          state: "error",
          error: { code: "key_rejected", message: "" },
        }),
      ],
      onlineDevices: 1,
    })
    env.devices = [
      {
        id: 7,
        name: "iPhone · Safari",
        userAgent: "Mozilla/5.0 (iPhone)",
        pairedAt: Date.UTC(2026, 11, 15),
        lastSeenAt: Date.now(),
        online: true,
        viaRelayId: "own-1",
        lastRelayId: null,
        excludedFrom: [{ relayId: "srn", reason: "over_limit" }],
        push: false,
      },
    ]
    mount()

    expect(screen.getByRole("switch", { name: "Use Home relay" })).toBeChecked()
    expect(screen.getAllByText("relay.example.com")).toHaveLength(2)
    expect(
      screen.getByText("Access key rejected; paste the relay link again")
    ).toBeInTheDocument()
    expect(screen.getByText("Online · via Home relay")).toBeInTheDocument()
    // Excluded only from the hidden SpaceRing relay: no quota note, and
    // SpaceRing is not named anywhere on the page.
    expect(screen.queryByText(/Only via|SpaceRing/)).toBeNull()
  })

  it("switches a self-hosted relay, and deletes it after asking", async () => {
    env.relayStatus = relay({ links: [srnLink(), ownLink()] })
    mount()

    fireEvent.click(screen.getByRole("switch", { name: "Use Home relay" }))
    await waitFor(() =>
      expect(relayApi.updateOwnRelay).toHaveBeenCalledWith({
        id: "own-1",
        enabled: false,
      })
    )

    await userEvent.click(
      screen.getByRole("button", { name: "More for Home relay" })
    )
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete" }))
    const dialog = await screen.findByRole("alertdialog")
    expect(relayApi.removeOwnRelay).not.toHaveBeenCalled()
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }))
    await waitFor(() =>
      expect(relayApi.removeOwnRelay).toHaveBeenCalledWith("own-1")
    )
  })

  it("resets this computer's identity after asking", async () => {
    mount()

    fireEvent.click(screen.getByRole("button", { name: "Reset identity" }))
    const dialog = await screen.findByRole("alertdialog")
    expect(relayApi.resetRelayIdentity).not.toHaveBeenCalled()
    fireEvent.click(within(dialog).getByRole("button", { name: "Reset" }))
    await waitFor(() => expect(relayApi.resetRelayIdentity).toHaveBeenCalled())
  })

  it("has no identity to reset before one exists", () => {
    env.relayStatus = relay({ hostId: null })
    mount()
    expect(
      screen.queryByRole("button", { name: "Reset identity" })
    ).not.toBeInTheDocument()
  })
})

describe("RemoteAccessSettings — direct access", () => {
  it("asks before opening to the local network, then starts", async () => {
    mount()
    await directKnown()

    fireEvent.click(screen.getByRole("switch", { name: "Direct access" }))
    const dialog = await screen.findByRole("alertdialog")
    expect(
      within(dialog).getByText("Open Codeg to the local network?")
    ).toBeInTheDocument()
    expect(api.startWebServer).not.toHaveBeenCalled()

    fireEvent.click(within(dialog).getByRole("button", { name: "Turn on" }))
    await waitFor(() =>
      expect(api.startWebServer).toHaveBeenCalledWith({
        port: 3080,
        host: "0.0.0.0",
        token: "secret",
      })
    )
  })

  it("starts a loopback-only service without asking", async () => {
    api.getWebServiceConfig.mockResolvedValue(config({ host: "127.0.0.1" }))
    mount()
    await directKnown()
    expand("Direct access settings")
    expect(
      screen.getByRole("combobox", { name: "Listen on" })
    ).toHaveTextContent("This computer only (127.0.0.1)")

    fireEvent.click(screen.getByRole("switch", { name: "Direct access" }))
    await waitFor(() =>
      expect(api.startWebServer).toHaveBeenCalledWith({
        port: 3080,
        host: "127.0.0.1",
        token: "secret",
      })
    )
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
  })

  it("shows the address when on, and follows a stop made in another window", async () => {
    api.getWebServerStatus.mockResolvedValue(info())
    mount()
    await waitFor(() =>
      expect(
        screen.getByRole("switch", { name: "Direct access" })
      ).toBeChecked()
    )
    expect(screen.getByText("192.168.1.10:3080")).toBeInTheDocument()

    api.getWebServerStatus.mockResolvedValue(null)
    await act(async () => {
      handlers.get("web-service://status-changed")?.({ running: false })
    })
    await waitFor(() =>
      expect(
        screen.getByRole("switch", { name: "Direct access" })
      ).not.toBeChecked()
    )
  })

  it("says when its port is taken", async () => {
    api.probeWebServicePort.mockResolvedValue({ port: 3080, state: "occupied" })
    mount()
    expect(
      await screen.findByText("Port 3080 is held by another process")
    ).toBeInTheDocument()
  })

  /** A start from elsewhere (the status bar, the restart at launch) uses the
   *  saved token: a new one is saved at once, not after a typing pause the
   *  page may not live to see. */
  it("saves a new token at once while stopped", async () => {
    const view = mount()
    await directKnown()
    expand("Direct access settings")
    api.updateWebServiceConfig.mockClear()

    fireEvent.click(screen.getByRole("button", { name: "Regenerate" }))
    expect(api.updateWebServiceConfig).toHaveBeenCalledWith({
      port: 3080,
      token: expect.stringMatching(/^[0-9a-f]{32}$/),
      host: "0.0.0.0",
    })
    view.unmount()
    expect(api.startWebServer).not.toHaveBeenCalled()
  })

  /** A port still being typed (here invalid) is not saved, and does not
   *  keep a new token — or the address chosen alongside — from being. */
  it("saves a new token and the chosen address despite an invalid port draft", async () => {
    mount()
    await directKnown()
    expand("Direct access settings")
    fireEvent.change(screen.getByLabelText("Port"), {
      target: { value: "" },
    })
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Listen on" }), {
      key: "Enter",
    })
    fireEvent.click(
      within(screen.getByRole("listbox")).getByRole("option", {
        name: "This computer only (127.0.0.1)",
      })
    )
    api.updateWebServiceConfig.mockClear()

    fireEvent.click(screen.getByRole("button", { name: "Regenerate" }))
    expect(api.updateWebServiceConfig).toHaveBeenCalledTimes(1)
    expect(api.updateWebServiceConfig).toHaveBeenCalledWith({
      port: 3080,
      token: expect.stringMatching(/^[0-9a-f]{32}$/),
      host: "127.0.0.1",
    })
  })

  it("saves an edit still waiting for its save when the page goes", async () => {
    const view = mount()
    await directKnown()
    expand("Direct access settings")
    api.updateWebServiceConfig.mockClear()

    fireEvent.change(screen.getByLabelText("Port"), {
      target: { value: "4100" },
    })
    expect(api.updateWebServiceConfig).not.toHaveBeenCalled()
    view.unmount()
    expect(api.updateWebServiceConfig).toHaveBeenCalledWith({
      port: 4100,
      token: "secret",
      host: "0.0.0.0",
    })
  })

  it("asks before a new token replaces the old one, then restarts with it", async () => {
    api.getWebServerStatus.mockResolvedValue(info())
    mount()
    await waitFor(() =>
      expect(
        screen.getByRole("switch", { name: "Direct access" })
      ).toBeChecked()
    )
    expand("Direct access settings")
    expect(screen.getByLabelText("Port")).toBeDisabled()

    fireEvent.click(screen.getByRole("button", { name: "Regenerate" }))
    const dialog = await screen.findByRole("alertdialog")
    expect(dialog).toHaveTextContent("Devices already added are not affected")
    fireEvent.click(within(dialog).getByRole("button", { name: "Regenerate" }))

    await waitFor(() =>
      expect(api.startWebServer).toHaveBeenCalledWith({
        port: 3080,
        host: "0.0.0.0",
        token: expect.not.stringMatching(/^secret$/),
      })
    )
    expect(api.stopWebServer).toHaveBeenCalled()
  })
})

describe("RemoteAccessSettings — where it runs", () => {
  it("served: direct access carries the page, so it is only shown", async () => {
    env.desktop = false
    env.clients = 2
    api.getWebServerStatus.mockResolvedValue(info())
    mount()

    expect(await screen.findByText("192.168.1.10:3080")).toBeInTheDocument()
    expect(screen.getByText("You're using it right now")).toBeInTheDocument()
    expect(
      screen.queryByRole("switch", { name: "Direct access" })
    ).not.toBeInTheDocument()
    expect(statusCard()).toHaveTextContent("2 devices in use")

    expand("Direct access settings")
    expect(screen.getByText("0.0.0.0:3080")).toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: "Regenerate" })
    ).not.toBeInTheDocument()
    expect(api.getWebServiceConfig).not.toHaveBeenCalled()
  })

  it("served to a device-token browser: the token is seen on the computer", async () => {
    env.desktop = false
    // The backend leaves the field out, not empty.
    const withoutToken: Partial<WebServerInfo> = info()
    delete withoutToken.token
    api.getWebServerStatus.mockResolvedValue(withoutToken as WebServerInfo)
    mount()
    await screen.findByText("192.168.1.10:3080")
    expand("Direct access settings")

    expect(
      screen.getByText("View the access token on this computer")
    ).toBeInTheDocument()
    expect(screen.queryByLabelText("Access token")).not.toBeInTheDocument()
  })

  it("inside a relay's Shell: says to manage it on the computer", () => {
    env.embedded = true
    env.ui = false
    env.desktop = false
    mount()

    expect(screen.getByText("Manage it on the computer")).toBeInTheDocument()
    expect(screen.queryAllByRole("switch")).toHaveLength(0)
    expect(api.getWebServerStatus).not.toHaveBeenCalled()
  })
})
