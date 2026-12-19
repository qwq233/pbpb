import '@mantine/core/styles.css'
import '@fontsource-variable/dm-sans'
import '@fontsource-variable/jetbrains-mono'
import 'asciinema-player/dist/bundle/asciinema-player.css'
import { createRoot } from 'react-dom/client'
import { useEffect, useRef, useState } from 'react'
import { Viewer } from './Viewer'
import {
  ActionIcon, Alert, Anchor, Box, Button, Code, Container, CopyButton,
  Divider, FileButton, Flex, Grid, Group, Kbd, MantineProvider, Menu, Paper, PasswordInput,
  SegmentedControl, Select, SimpleGrid, Stack, Switch, Text, Textarea, TextInput, Title,
  ThemeIcon, Tooltip, createTheme, useComputedColorScheme, useMantineColorScheme, useMatches,
} from '@mantine/core'
import {
  IconArrowRight, IconBook2, IconCheck, IconClock, IconCopy, IconDeviceDesktop,
  IconEraser, IconFile, IconFileText, IconLink, IconLock, IconMoon, IconSettings2,
  IconStack2, IconSun, IconTerminal2, IconTrash, IconUpload,
} from '@tabler/icons-react'

const theme = createTheme({
  primaryColor: 'apricot', defaultRadius: 'md', primaryShade: { light: 7, dark: 4 },
  autoContrast: true,
  colors: {
    gray: ['#f6f7fa', '#eef0f4', '#e3e6ed', '#d6dae4', '#abb1c0',
      '#70778b', '#60687b', '#4a5164', '#373d4c', '#252935'],
    apricot: ['#fff4eb', '#ffe5d2', '#ffcaa8', '#ffac7c', '#ff9864',
      '#f78044', '#e9672a', '#bc4616', '#99370f', '#812b0d'],
    dark: ['#f1f1f5', '#d9dae4', '#b3b4c4', '#9396aa', '#565969',
      '#363946', '#262832', '#1c1e27', '#161820', '#101117'],
  },
  fontFamily: '"DM Sans Variable", system-ui, sans-serif',
  fontFamilyMonospace: '"JetBrains Mono Variable", monospace',
  headings: { fontWeight: '720' },
})
const host = import.meta.env.DEV ? 'http://127.0.0.1:10002' : location.origin
const tabs = { paste: 'Paste', url: 'Short URL', manage: 'Manage' }
type Mode = keyof typeof tabs
type Receipt = { status: string; url: string; uuid?: string; sunset: string }
const currentMode = (): Mode => location.hash === '#manage' ? 'manage' : location.hash === '#url' ? 'url' : 'paste'

function Appearance() {
  const { colorScheme, setColorScheme } = useMantineColorScheme()
  const choices = { dark: IconMoon, light: IconSun, auto: IconDeviceDesktop }
  const Current = choices[colorScheme]
  return <Menu position="bottom-end" width={170}>
    <Menu.Target>
      <ActionIcon aria-label="Appearance" variant="default" size="lg"><Current size={18}/></ActionIcon>
    </Menu.Target>
    <Menu.Dropdown>
      <Menu.Label>Appearance</Menu.Label>
      {(['dark', 'light', 'auto'] as const).map(value => {
        const Icon = choices[value]
        return <Menu.Item key={value} leftSection={<Icon size={16}/>} onClick={() => setColorScheme(value)}
          rightSection={value === colorScheme && <IconCheck size={15}/>}>
          {{ dark: 'Dark', light: 'Light', auto: 'System' }[value]}
        </Menu.Item>
      })}
    </Menu.Dropdown>
  </Menu>
}

function Copy({ value, label }: { value: string; label: string }) {
  return <CopyButton value={value}>{({ copied, copy }) =>
    <Tooltip label={copied ? 'Copied' : label}>
      <ActionIcon aria-label={label} color={copied ? 'apricot' : 'gray'} variant="subtle" onClick={copy}>
        {copied ? <IconCheck size={17}/> : <IconCopy size={17}/>}
      </ActionIcon>
    </Tooltip>
  }</CopyButton>
}

function Guide() {
  return <Stack gap="md">
    <Title>API guide</Title>
    <Text>Send text, files or command output. Links expire within 30 days.</Text>
    <Paper withBorder p="md"><Stack gap="sm">{[
      'echo hello | curl -F c=@- ' + host + '/',
      'curl -F file=@log.txt -F s=3600 ' + host + '/?u=1',
      'curl -H "Accept: application/json" -d c=hello ' + host + '/',
      'curl -X REPORT ' + host + '/ID',
      'curl -X PUT -F c=@new.txt ' + host + '/UUID',
      'curl -X DELETE ' + host + '/UUID',
    ].map(cmd => <Group key={cmd} wrap="nowrap" gap="xs">
      <Text ff="monospace" fz={13} flex={1} miw={0}>{cmd}</Text>
      <Copy label="Copy command" value={cmd}/>
    </Group>)}</Stack></Paper>
    <Title order={3}>Upload and manage</Title>
    <Text>POST to / or /~label with content (c) or file (f). Use filename to override the name. Send form fields, multipart or JSON. Use text/plain or application/octet-stream for raw bytes. Add private=1 to disable the short ID. Anyone with the digest or long link can still read it.</Text>
    <Text>Use sunset (s) in seconds or an RFC 3339 timestamp. Choose ?u=1 for a single URL, ?r=1 to redirect or Accept: application/json for JSON. Save the UUID when creating a paste. Duplicates do not return it or renew expiry.</Text>
    <Text>GET /id returns raw bytes. Append an extension to select a content type. REPORT /id returns metadata. PUT or DELETE /uuid updates or deletes the paste. POST /u or /u/~label creates a redirect. GET /s shows active paste statistics.</Text>
    <Title order={3}>Preview</Title>
    <Text>Use /id/lexer/formatter?style=default for highlighting. Append #L-7 to jump to line 7. See <Anchor href={host + '/l'}>languages</Anchor>, <Anchor href={host + '/lf'}>formats</Anchor> and <Anchor href={host + '/ls'}>themes</Anchor>. Use /r/id.md or /r/id.rst for documents and /t/id for terminal recordings. POST to /r or /t for a preview.</Text>
    <Title order={3}>Namespaces</Title>
    <Text>POST /n/domain on the main host to register a configured domain and GET /n/domain to check it. On that domain use X-Namespace-Auth with the returned UUID to POST, PUT or DELETE /label.</Text>
  </Stack>
}

function Editor({mode}: {mode: Mode}) {
  const [content, setContent] = useState('')
  const [file, setFile] = useState<File | null>(null)
  const resetFile = useRef<() => void>(null)
  const [kind, setKind] = useState('text')
  const [expiry, setExpiry] = useState('2592000')
  const [label, setLabel] = useState('')
  const [key, setKey] = useState('')
  const [hidden, setHidden] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [result, setResult] = useState<Receipt>()
  const [max, setMax] = useState(33554432)
  const manage = mode === 'manage'
  const url = mode === 'url'
  const upload = kind === 'file'
  const size = upload ? file?.size ?? 0 : new Blob([content]).size
  const example = url ? 'curl -F c=https://example.org ' + host + '/u'
    : manage ? 'curl -X PUT -F c=@file ' + host + '/UUID'
    : 'echo "hello" | curl -F c=@- ' + host + '/'
  useEffect(() => {
    fetch(host + '/s', {headers: {Accept: 'application/json'}}).then(r => r.json())
      .then(s => setMax(s.max_bytes ?? 33554432)).catch(() => {})
  }, [])

  async function send(remove = false) {
    if (busy) return
    setError('')
    try {
      if (manage && !/^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(key.trim())) throw Error('Enter a valid management UUID.')
      if (remove && !confirm('Permanently delete this paste?')) return
      const body = new FormData()
      if (!remove) {
        if (!size && !(upload && file)) throw Error('Enter text or select a file.')
        if (size > max) throw Error('Paste exceeds the size limit.')
        if (upload && file) body.set('c', file)
        else body.set('c', new Blob([content]), '-')
        if (!manage) {
          if (/[./\\]/.test(label)) throw Error('Labels cannot contain a dot or slash.')
          if (hidden) body.set('p', '1')
          body.set('s', expiry)
        }
      }
      const path = manage ? '/' + key.trim() : (url ? '/u' : '') +
        (label.trim() ? '/~' + encodeURIComponent(label.trim()) : url ? '' : '/')
      setBusy(true)
      const response = await fetch(host + path, {
        method: remove ? 'DELETE' : manage ? 'PUT' : 'POST',
        body: remove ? undefined : body, headers: {Accept: 'application/json'},
      })
      const receipt = await response.json()
      if (!response.ok) throw Error(typeof receipt.status === 'string' ? receipt.status : JSON.stringify(receipt.status))
      setResult(receipt)
      if (remove) setKey('')
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Request failed')
    } finally { setBusy(false) }
  }

  const dark = useComputedColorScheme('dark') === 'dark'
  const padding = { base: 'md', sm: 'xl' }
  const rows = useMatches({ base: 7, sm: 11 })
  const optionGap = useMatches({ base: 16, md: 26 })
  const muted = dark ? 'dark.2' : 'gray.7'
  const title = manage ? 'Manage paste' : url ? 'Shorten a URL' : 'New paste'
  const accent = dark ? 'apricot.4' : 'apricot.8'

  return <Stack gap="lg">
    <Title order={1} fz={{ base: 28, sm: 34 }}>{title}</Title>
    <form onSubmit={e => { e.preventDefault(); void send() }}>
      <Flex gap="lg" direction={{ base: 'column', md: 'row' }} align="stretch">
        {!url && <Paper withBorder radius="lg" flex={1} miw={0}
          onDragOver={e => e.preventDefault()}
          onDrop={e => {
            if (!e.dataTransfer.files.length) return
            e.preventDefault()
            setKind('file')
            setFile(e.dataTransfer.files[0])
          }}>
          <Stack h="100%" gap={0}>
            <Group px="md" py="sm" justify="space-between" wrap="nowrap">
              <SegmentedControl value={kind} onChange={setKind} color={dark ? 'dark.5' : 'white'} data={[
                { value: 'text', label: <Group gap={7} w={64} justify="center" wrap="nowrap"><IconFileText size={16}/>Text</Group> },
                { value: 'file', label: <Group gap={7} w={64} justify="center" wrap="nowrap"><IconFile size={16}/>File</Group> },
              ]}/>
              <Button type="button" size="sm" variant="subtle" color="gray" c="dimmed" px="xs"
                leftSection={<IconEraser size={16}/>} onClick={() => {
                  setContent('')
                  setFile(null)
                  resetFile.current?.()
                }}>Clear</Button>
            </Group>
            <Divider/>
            <Box flex={1} px={padding} py="sm" bg={dark ? 'dark.8' : 'white'}>
              {upload ? <Stack align="center" justify="center" h="100%" mih={235}>
                <ThemeIcon variant="light" radius="xl" size={54}><IconUpload size={26}/></ThemeIcon>
                <Text fw={600}>{file?.name ?? 'Drop a file here'}</Text>
                <FileButton onChange={setFile} resetRef={resetFile}>{props =>
                  <Button {...props} variant="default">Choose file</Button>}
                </FileButton>
              </Stack> : <Textarea variant="unstyled" aria-label="Paste content"
                rows={rows} size="md" ff="monospace" spellCheck={false} autoCapitalize="off"
                placeholder="Paste your text or code here..."
                value={content} onChange={e => setContent(e.currentTarget.value)}
                onKeyDown={e => {
                  if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                    e.preventDefault()
                    void send()
                  }
                }}/>}
            </Box>
            <Divider/>
            <Group px="lg" py="sm" c={muted} justify="space-between" wrap="nowrap">
              <Text ff="monospace" fz={13} c={size > max ? 'red' : muted}>
                {size.toLocaleString()} B / {max / 1048576} MiB
              </Text>
              {upload ? <Text size="xs">One file per paste</Text> :
                <Group gap={5}><Kbd size="xs">Ctrl</Kbd><Text size="xs">+</Text><Kbd size="xs">Enter</Kbd></Group>}
            </Group>
          </Stack>
        </Paper>}
        <Paper withBorder radius="lg" p={padding} w={url ? '100%' : { base: '100%', md: 316 }}>
          <Stack h="100%" gap={optionGap}>
            {url ? <TextInput label="Destination URL" type="text" inputMode="url" autoCapitalize="off"
              placeholder="https://example.com/..." size="md" spellCheck={false} value={content}
              onChange={e => setContent(e.currentTarget.value)}
              rightSection={content && <ActionIcon variant="subtle" color="gray" aria-label="Clear URL"
                onClick={() => setContent('')}><IconEraser size={17}/></ActionIcon>}/>
              : <Group gap="xs" wrap="nowrap">
              <IconSettings2 size={20}/>
              <Title order={2} size="h4">{manage ? 'Management' : 'Options'}</Title>
            </Group>}
            {manage ? <>
              <PasswordInput label="Management UUID" value={key} autoComplete="off"
                onChange={e => setKey(e.currentTarget.value)} placeholder="UUID from your receipt"/>
              <Text size="sm" c="dimmed">Updating a paste keeps its original expiry and visibility.</Text>
              <Button type="button" mt="auto" color="red" variant="light" disabled={busy}
                onClick={() => send(true)} leftSection={<IconTrash size={16}/>}>Delete paste</Button>
            </> : <>
              <SimpleGrid cols={url ? { base: 1, sm: 2 } : 1} spacing={optionGap}>
                <Select label="Expires in" value={expiry} onChange={v => v && setExpiry(v)} allowDeselect={false}
                  leftSection={<IconClock size={17}/>} size="md" data={[
                    ['2592000','30 days'], ['604800','7 days'], ['86400','1 day'],
                    ['3600','1 hour'], ['600','10 minutes'],
                  ].map(([value,label]) => ({ value, label }))}/>
                <TextInput size="md" label="Custom label" leftSection={<IconLink size={17}/>} placeholder="Optional"
                  value={label} onChange={e => setLabel(e.currentTarget.value)}/>
              </SimpleGrid>
              {!url && <Stack gap={6}>
                <Group wrap="nowrap" justify="space-between">
                  <Group gap={7}><IconLock size={16}/><Text component="label" htmlFor="private" size="sm" fw={600}>Private paste</Text></Group>
                  <Switch id="private" checked={hidden} onChange={e => setHidden(e.currentTarget.checked)}/>
                </Group>
                <Text size="sm" c={muted}>{hidden
                  ? 'Anyone with the long link, digest or label can still read it.'
                  : 'Turn on to skip the short ID.'}</Text>
              </Stack>}
            </>}
            <Button type="submit" c={dark ? 'dark.9' : 'white'} mt={manage ? 0 : 'auto'} size="md" fullWidth loading={busy}
              rightSection={<IconArrowRight size={18}/>}>
              {url ? 'Shorten URL' : manage ? 'Update paste' : 'Create paste'}
            </Button>
          </Stack>
        </Paper>
      </Flex>
    </form>
    {error && <Alert role="alert" color="red">{error}</Alert>}
    {result && <Alert title={error || busy ? 'Previous submission' : 'Paste ' + result.status} role="status">
      {result.status !== 'deleted' && <Stack gap="xs">
        <Group gap="xs"><Anchor href={result.url}>{result.url}</Anchor><Copy label="Copy link" value={result.url}/></Group>
        {result.uuid && <><Group gap="xs"><Code>{result.uuid}</Code><Copy label="Copy UUID" value={result.uuid}/></Group>
          <Text size="sm">Save this UUID now to update or delete the paste.</Text></>}
        <Text size="sm">Expires {new Date(result.sunset).toLocaleString()}</Text>
      </Stack>}
    </Alert>}
    <Paper radius="lg" bg={dark ? 'dark.8' : 'gray.1'} px="lg" py="md">
      <Group wrap="nowrap" gap="sm">
        <ThemeIcon size="md" variant="transparent" c={accent}><IconTerminal2 size={20}/></ThemeIcon>
        <Text ff="monospace" fz={{ base: 'xs', sm: 'sm' }} flex={1} miw={0} c={dark ? 'dark.1' : 'dark.7'}>{example}</Text>
        <Copy label="Copy command" value={example}/>
      </Group>
    </Paper>
  </Stack>
}

function App() {
  const [mode, setMode] = useState(currentMode)
  const dark = useComputedColorScheme('dark') === 'dark'
  useEffect(() => {
    const change = () => setMode(currentMode())
    addEventListener('hashchange', change)
    return () => removeEventListener('hashchange', change)
  }, [])
  const api = location.pathname === '/a'
  const viewer = location.pathname === '/t' || location.pathname.split('/').length > 2
  const icons = { paste: IconFileText, url: IconLink, manage: IconLock }

  return <Box bg={dark ? 'dark.9' : 'gray.0'} mih="100vh">
    <Box component="header" bg={dark ? 'dark.8' : 'white'}>
      <Container size={1110} py="md">
        <Grid align="center" gap={{ base: 'sm', sm: 'xl' }}>
          <Grid.Col span="content">
            <Anchor href="/" underline="never" c={dark ? 'white' : 'dark.9'}>
              <Group gap={9}>
                <ThemeIcon size={36} radius="md" c={dark ? 'dark.9' : 'white'}><IconStack2 stroke={2.4} size={24}/></ThemeIcon>
                <Text fz={25} fw={850}>pbpb</Text>
              </Group>
            </Anchor>
          </Grid.Col>
          <Grid.Col span={{ base: 12, sm: 'content' }} order={{ base: 3, sm: 1 }}>
            <Group component="nav" aria-label="Tools" gap={4} wrap="nowrap" justify="space-between">
              {(Object.keys(tabs) as Mode[]).map(m => {
                const Icon = icons[m]
                const active = !api && !viewer && mode === m
                return <Button key={m} component="a" href={m === 'paste' ? '/' : '/#' + m}
                  variant={active ? 'light' : 'subtle'} color={active ? 'apricot' : 'gray'}
                  c={active ? undefined : dark ? 'dark.2' : 'gray.7'} px={{ base: 9, sm: 14 }}
                  size="sm" aria-current={active ? 'page' : undefined}
                  leftSection={<Icon size={16}/>}>{tabs[m]}</Button>
              })}
            </Group>
          </Grid.Col>
          <Grid.Col span="auto" order={2}>
            <Group justify="end" gap="sm" wrap="nowrap">
              <Button component="a" href="/a" variant={api ? 'light' : 'subtle'}
                color={api ? 'apricot' : 'gray'} leftSection={<IconBook2 size={17}/>} px="xs">API guide</Button>
              <Appearance/>
            </Group>
          </Grid.Col>
        </Grid>
      </Container>
      <Divider/>
    </Box>
    <Container component="main" size={api || (!viewer && mode === 'url') ? 'sm' : 1110} py={{ base: 'lg', sm: 48 }}>
      {viewer ? <Viewer/> : api ? <Guide/> : <Editor key={mode} mode={mode}/>}
    </Container>
  </Box>
}
createRoot(document.getElementById('root')!).render(
  <MantineProvider theme={theme} defaultColorScheme="dark"><App/></MantineProvider>,
)
