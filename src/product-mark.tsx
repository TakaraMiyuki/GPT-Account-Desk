import mark from '../src-tauri/icons/icon.png';

export function ProductMark({size = 24, flat = false}: {size?: number; flat?: boolean}) {
  if (flat) return <svg className="product-mark" width={size} height={size} viewBox="14 18 74 60" aria-hidden="true">
    <path fill="currentColor" d="M16.7 73.7 43.9 21.8h14.7l25.5 51.9H67.5l-9-18.3-12.8 4.5-5.1 1.1 5.4-9.5 8.8-5.7-3.6-7.4-19 35.3Z"/>
    <circle fill="currentColor" cx="73.19" cy="25.3" r="5.71"/>
  </svg>;
  return <img className="product-mark" src={mark} width={size} height={size} alt="" draggable={false}/>;
}
