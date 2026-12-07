import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';

export function ReauthFields({
  idPrefix,
  requireTotp,
  codeLabel = '6 位动态验证码或恢复码',
}: {
  idPrefix: string;
  requireTotp: boolean;
  codeLabel?: string;
}) {
  return (
    <>
      <div className="space-y-2">
        <Label htmlFor={`${idPrefix}-pwd`}>当前密码</Label>
        <Input
          id={`${idPrefix}-pwd`}
          name="current_password"
          type="password"
          required
          maxLength={128}
          autoComplete="current-password"
        />
      </div>
      {requireTotp && (
        <div className="space-y-2">
          <Label htmlFor={`${idPrefix}-code`}>{codeLabel}</Label>
          <Input
            id={`${idPrefix}-code`}
            name="code"
            required
            maxLength={16}
            autoComplete="one-time-code"
            className="font-mono tracking-widest"
          />
        </div>
      )}
    </>
  );
}
