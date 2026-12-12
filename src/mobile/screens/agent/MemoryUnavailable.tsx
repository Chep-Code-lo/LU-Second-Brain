import { Page, Sheet, Button } from '../../ui'
import { useSheet } from '../../nav'

const message = 'Manage memory in a scoped conversation on desktop. Mobile memory access is unavailable.'
export default function MemoryUnavailable() {
  return <Page title="Memory" screen="settings-memory"><p>{message}</p></Page>
}
export function MemoryUnavailableSheet() {
  const sheet = useSheet()
  return <Sheet title="Memory" footer={<Button onPress={() => sheet.close()}>Close</Button>}><p>{message}</p></Sheet>
}
