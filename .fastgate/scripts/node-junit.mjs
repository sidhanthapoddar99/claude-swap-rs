// Node's JUnit report, with its cases in a <testsuite>: Node writes them
// straight under <testsuites>, where fastgate accepts none.
import { junit } from "node:test/reporters";

export default async function* (source) {
  for await (const part of junit(source)) {
    yield part.replace("<testsuites>", '<testsuites><testsuite name="herdr">').replace("</testsuites>", "</testsuite></testsuites>");
  }
}
