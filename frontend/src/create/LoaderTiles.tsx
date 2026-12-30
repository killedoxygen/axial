import type { JSX } from 'preact';
import { LOADER_LABELS, LOADER_TAGLINES } from './defaults';
import { SelectField } from '../ui/Select';
import { LoaderLogo } from './loader-logos';
import { loaderKeyFromSourceId, type CreateSourceId } from './versions';
import type { CreateForm } from './use-create-form';

/**
 * One logo tile per loader, the chosen one named once beside them. Its name is where another of its versions is
 * chosen, so the form has the same lines for every loader.
 */
export function LoaderTiles({
  source,
  build,
}: {
  source: CreateForm['source'];
  build: CreateForm['loaderBuild'];
}): JSX.Element {
  const options = source.options.length > 0 ? source.options : [{ id: source.id, label: source.label, enabled: true }];
  return (
    <div class="cp-cr-loaders" role="radiogroup" aria-label="Loader">
      {options.map((option) => {
        const key = loaderKeyFromSourceId(option.id);
        const unsupported = source.unsupported(key);
        return (
          <button
            key={option.id}
            type="button"
            class="cp-cr-loader"
            data-sound="choose"
            role="radio"
            aria-checked={source.id === option.id}
            aria-label={option.label || LOADER_LABELS[key]}
            title={unsupported ? 'None of your picks runs on this loader' : LOADER_TAGLINES[key]}
            disabled={!option.enabled || unsupported}
            onClick={() => source.choose(option.id as CreateSourceId)}
          >
            <LoaderLogo loader={key} size={18} />
          </button>
        );
      })}
      {build.shown ? (
        <SelectField
          value={build.value}
          onChange={build.choose}
          options={build.options}
          shown={[source.label, build.chosen].filter(Boolean).join(' ')}
          ariaLabel={`${source.label} version`}
        />
      ) : (
        <b>{source.label}</b>
      )}
    </div>
  );
}
