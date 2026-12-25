/** A project POM or a POM installed in the local Maven repository. */
export function isMavenPom(path: string): boolean {
  return /(^|[\\/])(?:pom\.xml|[^\\/]+\.pom)$/i.test(path);
}
